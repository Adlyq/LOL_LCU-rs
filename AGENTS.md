# AGENTS.md

Windows 专用 Rust 桌面程序：通过本地 LOL 客户端（LCU）的 HTTP + WebSocket 驱动自动接受、跳过点赞、选人分析与抢英雄；UI 是纯 Win32 透明覆盖层加系统托盘。功能、架构与参考资料见 `README.md`。

## 产品优先级

- 优先保证海克斯大乱斗与极地大乱斗的体验；排位、匹配相关功能降低权重，仅在顺手时修正或补全。
- 海克斯候选自动识别方案待定，仅记录；当前使用 F6/F7/F8 手动面板（银/金/彩互斥切换），不引入 OCR 依赖。

## 构建与验证

- `.cargo/config.toml` 固定 `target = "x86_64-pc-windows-msvc"`，所以 Linux 上裸跑 `cargo check` / `cargo build` 会直接失败。Windows 目标验证用：`cargo check --target x86_64-pc-windows-gnu`；装了 mingw-w64 时 `cargo build --target x86_64-pc-windows-gnu` 也能产出可执行文件。核心库的 Linux 测试需显式指定 `--target x86_64-unknown-linux-gnu`。
- 包名是 `rust_app`，二进制是 `lol_lcu`（`[[bin]]`），产物在 `target/<target>/<profile>/lol_lcu.exe`。
- 核心库 `lol_lcu_core`（`src/lib.rs`：app/lcu/logging）不依赖 Win32，可在 Linux 上测试：`cargo test --lib --target x86_64-unknown-linux-gnu`、`cargo clippy --lib --target x86_64-unknown-linux-gnu -- -D warnings`（非 Windows 使用 vendored OpenSSL）。Win32 UI 只在 bin 的 `src/win`，运行时行为只能在 Windows + 已登录的 LeagueClient 上手动验证；日志输出到控制台并按天写入配置目录下的 `app.log.<日期>`，`RUST_LOG=debug` 才有细节，`trace` 会打 WS 原始报文。
- CI：`.github/workflows/ci.yml` 在 push/PR 上跑 Windows clippy/格式检查与 Linux 核心库测试；`.github/workflows/release.yml` 只在推送 `v*` tag 时用 windows-latest 构建 msvc release 并上传 exe。
- `cargo clippy --target x86_64-pc-windows-gnu -- -D warnings` 必须 0 告警，`cargo +nightly fmt --check` 必须通过；CI 跑同样的检查（见「Rust 风格」）。

## 架构约束

- 单一事件总线：LCU WebSocket、托盘菜单、HUD2 点击、F1 热键、定时器到期全部转成 `AppEvent`（`src/app/event.rs`）送进 `MainLoop`（`src/app/main_loop.rs`）。`MainLoop` 是 `RuntimeState` 的唯一写者，处理完把新的 `ViewModel` 快照发到 `tokio::sync::watch`（`src/app/viewmodel.rs`）。
- UI 跑在一个独立的 `std::thread`（`src/win/overlay.rs`）：HUD1、HUD2、托盘的窗口类注册、窗口创建、GDI 绘制和消息泵都在这个线程内。跨线程只能用 `OverlaySender::wake_up()`（`PostMessageW(WM_VM_UPDATED)`）唤醒重绘；`SendHwnd` 的 `unsafe impl Send/Sync` 只为这种用法存在，不要把这些 HWND 交给 tokio 任务直接操作。
- 改行为 = 新增 `AppEvent` 变体 + `MainLoop::run` 分支 + `ViewModel` 字段。UI 代码只按快照画图，不判断业务状态，也不直接发网络请求。
- 新增 LCU WebSocket 事件：在 `lcu::dto::LcuNotification::parse` 增加 URI 解析，并在 `MainLoop::handle_lcu_event` 增加分支；`websocket.rs` 不再维护 URI 白名单。
- `src/lcu/api/*` 只做单次 HTTP 调用和反序列化，重试与状态判断放在 `app` 层；阶段字符串用 `lcu::api::gameflow` 里的常量，不要写字面量。选人/游戏流程/就绪检查在 `lcu::dto` 解析为类型；战绩（列表与详情）在 API 层统一解析为 `MatchData`，`app` 层不再手工读取 `Value`。
- 长循环一律带 `CancellationToken`（`app/tasks.rs`、`app/scout.rs`、`app/sniper.rs`），由 `MainLoop` 在阶段切换/退出时 cancel；不要用 `AbortHandle` 或裸 loop。
- 错误处理：应用层 `anyhow::Result`，模块/API 层 `thiserror`（`LcuApiError`）；共享状态用 `parking_lot::Mutex`；日志用 `tracing`。

## 运行环境事实

- 凭据来自扫描 `LeagueClient*.exe` 进程命令行里的 `--app-port` 与 `--remoting-auth-token`；认证头固定 `Basic base64("riot:<token>")`；所有请求走 `https://127.0.0.1:<port>` 并忽略自签名证书（`native-tls`）。不要收紧 TLS 校验或换 TLS 后端——会直接连不上。
- 配置在 `%APPDATA%\lol-lcu\config.toml`（旧 `config.json` 自动迁移），`AppConfig` 带 `#[serde(default)]` 与 `version` 迁移标记，`load` 会归一化范围并回写旧配置。`auto_accept_delay_secs` 已接入自动接受倒计时（默认 5 秒，上限 15 秒）。
- 单实例靠 `Global\LOL_LCU_SingleInstance` mutex：已有实例在跑时新进程退出（release 弹 MessageBox，debug 打印一行），排查“双击没反应”先看这个。
- release 构建是 `windows_subsystem = "windows"`，没有自己的控制台，只能通过 `AttachConsole` 继承启动它的终端；日志同时写入 `%APPDATA%\lol-lcu\app.log.<日期>`，崩溃日志与生命周期写入同目录 `crash.log`。
- 战绩优先查 LCU 本地接口，为空或失败时回退 SGP（`src/lcu/api/match_history.rs`，国服走腾讯 `bgp` 域名），所以同一接口在不同区服/网络下返回不同。
- 英雄胜率/梯度来自 `src/providers`：国服区服走 QQ101，外服走 OP.GG，按 `gameData.queue.gameMode` 选模式（`CLASSIC`→排位、`ARAM`→大乱斗、`KIWI`→海克斯大乱斗）；LCU 未给出 `gameMode` 时用 `champion_data_mode` 兜底。QQ101 的大乱斗/海克斯榜只给排名，梯度按排名百分位折算 T1–T5。
- 网络数据缓存：`MatchRepository` 由 `MainLoop` 持有并跨 Scout 复用，战绩 TTL 2 分钟、对局详情 15 分钟，`EndOfGame`/断线失效；英雄与静态数据分别缓存 10 分钟/1 小时，带并发去重与指数退避重试。
- 海克斯三选一候选没有本地 LCU 接口，现有项目都靠屏幕 OCR 识别；海克斯面板固定读取 OP.GG 的 aram-augments（评级/强度/受欢迎度），不读取当前候选。

## UI 细节

- HUD2 的容器与槽位几何是 1920x1080 模板常量按 LCU 窗口尺寸缩放（`src/win/hud2.rs` 顶部的 `SLOT_*` / `BENCH_*`）。调位置改常量，不要在绘制或命中测试里额外叠偏移。
- HUD1 按阶段切换：`Lobby`/`Matchmaking` 显示上一局，`ChampSelect` 显示组黑/评分/选中英雄，`GameStart` 显示对局加载，`InProgress` 默认隐藏；F1 切换 HUD1，F6/F7/F8 分别切换银/金/彩海克斯面板（互斥，再按隐藏）。
- HUD 字体大小与配色通过托盘右键菜单修改，写入 `%APPDATA%\lol-lcu\config.toml` 的 `hud_style`；UI 线程在 `ViewModel.hud_style` 变化时重建字体并重绘。
- HUD2 用 `WM_NCHITTEST` 只让槽位区域可点，其余区域透明穿透；点击生成 `AppEvent::BenchClick`，由 `MainLoop` 启停 sniper 任务。
- HUD1 文字用 GDI + `Microsoft YaHei` 手动排版，没有布局引擎，行高/坐标都是算出来的。
- HUD 表格列宽用 `GetTextExtentPoint32W` 实测文本宽度后截断/右对齐，不要按字符数估算宽度。

## Rust 风格（Google）

机械规则由配置强制，提交前必须跑通：

```bash
cargo +nightly fmt --check                                      # rustfmt.toml，部分选项仅 nightly
cargo clippy --target x86_64-pc-windows-gnu --all-targets -- -D warnings   # Cargo.toml [lints.*] + clippy.toml
cargo clippy --release --target x86_64-pc-windows-gnu --all-targets -- -D warnings   # 检查 release 专属分支
cargo deny check bans                                           # deny.toml，需 cargo-deny
cargo test --lib --target x86_64-unknown-linux-gnu              # 核心库（Linux）
```

- 风格依据：[Google Rust Style Guide](https://google.github.io/styleguide/rustguide.html)；工具配置参考 [Google-Rust-Style-Guide](https://github.com/DaniAkash/Google-Rust-Style-Guide)。
- `rust-toolchain.toml` 固定 stable（指南禁止 unstable 特性）；格式化单独用 nightly rustfmt。
- 例外只能写成 `#[expect(clippy::lint, reason = "…")]`，不要裸 `#[allow]`，也不要改 lint 配置来消警告。
- 工具查不到的约定：跨模块函数调用写成 `module::function()`，类型不加模块前缀；不用 glob 导入；每个模块顶部写 `//!`；`unsafe` 块必须有 `// SAFETY:`；必须 panic 时用 `expect` 写明原因；避免元组返回，用具名结构体。
- `Arc` 在 `src/main.rs` 记录了一次 crate 级例外（跨 tokio 任务与 UI 线程共享状态）；新增共享所有权前先确认没有更简单的所有权结构。

## 约定

- 注释、日志、提交信息用中文；提交前缀沿用 `feat: ` / `fix: ` / `refactor: `（见 `git log`）。
