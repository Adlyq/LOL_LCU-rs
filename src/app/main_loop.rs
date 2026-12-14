//! 核心事件循环：唯一的业务决策与 `RuntimeState` 写入点。

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep, sleep_until, timeout, Instant};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::{debug, info, warn};

use crate::app::config::SharedConfig;
use crate::app::event::{AppEvent, ScoutTarget, TimerId, TrayAction};
use crate::app::ports::{UiPort, WindowPort};
use crate::app::scout::{ScoutOptions, ScoutService};
use crate::app::sniper::SniperService;
use crate::app::state::{ActivePick, RuntimeState};
use crate::app::viewmodel::{HudRow, HudRowKind, ViewModel};
use crate::app::{handlers, premade, tasks};
use crate::lcu::api::{gameflow, LcuClient};
use crate::lcu::dto::{ChampSelectSession, LcuNotification, ReadyCheckState};
use crate::providers::champion_data::ChampionDataService;

#[derive(Debug, Clone)]
struct ScoreLine {
    content: String,
    grade: Option<String>,
}

/// `MainLoop` 的依赖集合，避免构造参数继续膨胀。
pub struct MainLoopContext {
    pub event_tx: mpsc::Sender<AppEvent>,
    pub event_rx: mpsc::Receiver<AppEvent>,
    pub view_model_tx: watch::Sender<ViewModel>,
    pub ui: Arc<dyn UiPort>,
    pub window: Arc<dyn WindowPort>,
    pub state: Arc<Mutex<RuntimeState>>,
    pub config: SharedConfig,
    pub champ_select_active: Arc<AtomicBool>,
    pub shutdown: CancellationToken,
}

pub struct MainLoop {
    event_tx: mpsc::Sender<AppEvent>,
    event_rx: mpsc::Receiver<AppEvent>,
    view_model_tx: watch::Sender<ViewModel>,
    ui: Arc<dyn UiPort>,
    window: Arc<dyn WindowPort>,
    state: Arc<Mutex<RuntimeState>>,
    config: SharedConfig,
    champ_select_active: Arc<AtomicBool>,
    session_tx: watch::Sender<Option<ChampSelectSession>>,
    api: Option<LcuClient>,
    champion_data: Arc<ChampionDataService>,

    // 定时器代次：新调度/取消时递增，过期任务的事件会被忽略
    hide_generation: u64,
    accept_generation: u64,
    accept_scheduled: bool,
    play_again_generation: u64,
    reconnect_generation: u64,

    // 缓存分析结果以便重新排序渲染
    premade_message: String,
    my_scores: HashMap<String, ScoreLine>,
    their_scores: HashMap<String, ScoreLine>,

    shutdown: CancellationToken,
    tasks: TaskTracker,

    // 任务取消令牌
    scout_token: Option<CancellationToken>,
    sniper_token: Option<CancellationToken>,
    lcu_token: Option<CancellationToken>,
}

impl MainLoop {
    pub fn new(context: MainLoopContext) -> Self {
        let MainLoopContext {
            event_tx,
            event_rx,
            view_model_tx,
            ui,
            window,
            state,
            config,
            champ_select_active,
            shutdown,
        } = context;
        let (session_tx, _session_rx) = watch::channel(None::<ChampSelectSession>);

        let initial_view_model = {
            let config = config.lock();
            let mut view_model = view_model_tx.borrow().clone();
            view_model.auto_accept_enabled = config.auto_accept_enabled;
            view_model.auto_honor_skip = config.auto_honor_skip;
            view_model.auto_play_again = config.auto_play_again;
            view_model.auto_reconnect = config.auto_reconnect;
            view_model.champion_data = config.champion_data;
            view_model.premade_champ_select = config.premade_champ_select;
            view_model.memory_monitor = config.memory_monitor;
            view_model
        };
        let _ = view_model_tx.send(initial_view_model);

        Self {
            event_tx,
            event_rx,
            view_model_tx,
            ui,
            window,
            state,
            config,
            champ_select_active,
            session_tx,
            api: None,
            champion_data: ChampionDataService::shared(),
            hide_generation: 0,
            accept_generation: 0,
            accept_scheduled: false,
            play_again_generation: 0,
            reconnect_generation: 0,
            premade_message: String::new(),
            my_scores: HashMap::new(),
            their_scores: HashMap::new(),
            shutdown,
            tasks: TaskTracker::new(),
            scout_token: None,
            sniper_token: None,
            lcu_token: None,
        }
    }

    fn send_vm(&self, view_model: ViewModel) {
        if self.view_model_tx.send(view_model).is_ok() {
            self.ui.wake();
        }
    }

    pub async fn run(&mut self) {
        info!("主逻辑循环已启动");

        loop {
            let event = tokio::select! {
                _ = self.shutdown.cancelled() => break,
                event = self.event_rx.recv() => event,
            };
            let Some(event) = event else {
                break;
            };
            match event {
                AppEvent::LcuConnected(api) => {
                    info!("事件处理: LcuConnected");
                    self.api = Some(api.clone());
                    let mut view_model = self.view_model_tx.borrow().clone();
                    view_model.is_connected = true;
                    view_model.hud1_visible = true;
                    view_model.hud1_title = "已连接 LCU".to_string();
                    self.send_vm(view_model);

                    // 1. 创建新的 LCU 令牌并启动后台任务
                    if let Some(token) = self.lcu_token.take() {
                        token.cancel();
                    }
                    let lcu_token = CancellationToken::new();
                    self.lcu_token = Some(lcu_token.clone());

                    let memory_api = api.clone();
                    let monitor_config = self.config.clone();
                    let memory_token = lcu_token.clone();
                    self.tasks.spawn(async move {
                        tasks::memory_monitor_loop(memory_api, monitor_config, memory_token).await;
                    });

                    let window_fix_api = api.clone();
                    let window_fix_token = lcu_token.clone();
                    let window_fix_port = self.window.clone();
                    self.tasks.spawn(async move {
                        tasks::window_fix_loop(window_fix_api, window_fix_port, window_fix_token)
                            .await;
                    });

                    let position_event_sender = self.event_tx.clone();
                    let position_token = lcu_token.clone();
                    let position_window_port = self.window.clone();
                    let position_active = self.champ_select_active.clone();
                    self.tasks.spawn(async move {
                        tasks::window_position_monitor_loop(
                            position_event_sender,
                            position_window_port,
                            position_active,
                            position_token,
                        )
                        .await;
                    });
                }
                AppEvent::LcuDisconnected => {
                    warn!("事件处理: LcuDisconnected, 执行清理");
                    self.api = None;
                    self.reset_scout_results();
                    if let Some(token) = self.lcu_token.take() {
                        token.cancel();
                    }
                    if let Some(token) = self.scout_token.take() {
                        token.cancel();
                    }
                    if let Some(token) = self.sniper_token.take() {
                        token.cancel();
                    }

                    self.champ_select_active.store(false, Ordering::Relaxed);
                    let _ = self.session_tx.send(None);
                    self.state.lock().cancel_pick_task();
                    let mut view_model = self.view_model_tx.borrow().clone();
                    view_model.is_connected = false;
                    view_model.current_phase = "Disconnected".to_string();
                    view_model.hud1_title = "等待 LCU 连接...".to_string();
                    view_model.hud1_lines.clear();
                    view_model.hud2_selected_slot = None;
                    view_model.bench_champion_ids.clear();
                    self.send_vm(view_model);
                }
                AppEvent::Lcu(notification) => {
                    self.handle_lcu_event(notification).await;
                }
                AppEvent::TrayAction(action) => {
                    self.handle_tray_action(action).await;
                }
                AppEvent::BenchClick { slot, champion_id } => {
                    self.handle_bench_click(slot, champion_id).await;
                }
                AppEvent::SniperFinished { champion_id } => {
                    let cleared = {
                        let mut state = self.state.lock();
                        let matches_active = state
                            .active_pick
                            .is_some_and(|active| active.champion_id == champion_id);
                        if matches_active {
                            state.cancel_pick_task();
                        }
                        matches_active
                    };
                    if cleared {
                        if let Some(token) = self.sniper_token.take() {
                            token.cancel();
                        }
                        let mut view_model = self.view_model_tx.borrow().clone();
                        view_model.hud2_selected_slot = None;
                        self.send_vm(view_model);
                    }
                }
                AppEvent::HotKeyF1 => {
                    self.toggle_hud1().await;
                }
                AppEvent::TimerFired { id, generation } => {
                    self.handle_timer_fired(id, generation).await;
                }
                AppEvent::ScoutResult {
                    puuid,
                    content,
                    grade,
                    target,
                } => {
                    self.handle_scout_result(puuid, content, grade, target)
                        .await;
                }
                AppEvent::WindowRectUpdated {
                    x,
                    y,
                    width,
                    height,
                    zoom_scale,
                } => {
                    self.update_window_rect(x, y, width, height, zoom_scale)
                        .await;
                }
                AppEvent::Quit => {
                    info!("收到退出信号，终止主循环");
                    self.shutdown.cancel();
                    break;
                }
            }
        }

        self.shutdown_services().await;
        info!("主逻辑循环已退出");
    }

    async fn shutdown_services(&mut self) {
        for token in [
            self.lcu_token.take(),
            self.scout_token.take(),
            self.sniper_token.take(),
        ]
        .into_iter()
        .flatten()
        {
            token.cancel();
        }
        self.tasks.close();
        if timeout(Duration::from_secs(2), self.tasks.wait())
            .await
            .is_err()
        {
            warn!("后台任务未在 2 秒内退出，交由进程退出回收");
        }
    }

    fn reset_scout_results(&mut self) {
        self.premade_message.clear();
        self.my_scores.clear();
        self.their_scores.clear();
    }

    async fn handle_lcu_event(&mut self, notification: LcuNotification) {
        match notification {
            LcuNotification::GameflowPhase(phase) => self.handle_phase_changed(phase).await,
            LcuNotification::ChampSelect(session) => self.handle_session_updated(session).await,
            LcuNotification::ReadyCheck(ready_check) => {
                self.handle_ready_check(ready_check).await;
            }
            LcuNotification::PreEndOfGameSequence(name) => {
                self.handle_pre_end_of_game_sequence(name);
            }
        }
    }

    async fn handle_phase_changed(&mut self, phase: String) {
        info!(
            "阶段状态转移: {} -> {}",
            self.view_model_tx.borrow().current_phase,
            phase
        );
        let mut view_model = self.view_model_tx.borrow().clone();
        view_model.current_phase = phase.clone();

        self.champ_select_active
            .store(phase == gameflow::CHAMP_SELECT, Ordering::Relaxed);
        view_model.hud2_visible = phase == gameflow::CHAMP_SELECT;
        view_model.hud1_visible = true;

        // 1. 任务生命周期管理
        if phase != gameflow::CHAMP_SELECT {
            if let Some(token) = self.sniper_token.take() {
                debug!("正在取消抢人任务 (离开选人阶段)");
                token.cancel();
            }
            self.state.lock().cancel_pick_task();
            let _ = self.session_tx.send(None);
            view_model.hud2_selected_slot = None;
            view_model.bench_champion_ids.clear();
        }

        let is_in_game_process = phase == gameflow::CHAMP_SELECT
            || phase == gameflow::IN_PROGRESS
            || phase == gameflow::GAME_START
            || phase == gameflow::RECONNECT;
        if !is_in_game_process {
            if let Some(token) = self.scout_token.take() {
                debug!("正在取消战绩分析任务 (非游戏进程)");
                token.cancel();
            }
            self.cancel_hide();
            view_model.hud1_title = if phase == gameflow::NONE {
                "已连接".to_string()
            } else {
                format!("当前阶段: {}", phase)
            };
            view_model.hud1_lines.clear();
            self.reset_scout_results();
        } else {
            view_model.hud1_title = format!("当前阶段: {}", phase);
        }

        {
            let mut state = self.state.lock();
            if phase != gameflow::CHAMP_SELECT && phase != gameflow::IN_PROGRESS {
                state.reset_premade_status();
                state.cancel_pick_task();
                view_model.hud2_selected_slot = None;
            }
        }

        if phase == gameflow::IN_PROGRESS || phase == gameflow::GAME_START {
            let should_analyze = {
                let mut state = self.state.lock();
                let first_ingame_analysis = !state.premade_ingame_done;
                state.premade_ingame_done = true;
                first_ingame_analysis || (self.my_scores.is_empty() && self.their_scores.is_empty())
            };
            if should_analyze {
                self.start_ingame_scout().await;
            }
            self.schedule_hide(Duration::from_secs(120));
        } else if phase == gameflow::CHAMP_SELECT {
            self.cancel_hide();
        } else if phase == gameflow::PRE_END_OF_GAME || phase == gameflow::END_OF_GAME {
            self.handle_end_of_game().await;
        }

        self.apply_auto_gameflow_timers(&phase);

        self.send_vm(view_model);
    }

    /// 按 Akari 的阶段延时表调度自动返回房间与自动重连。
    fn apply_auto_gameflow_timers(&mut self, phase: &str) {
        let (auto_play_again, auto_reconnect) = {
            let config = self.config.lock();
            (config.auto_play_again, config.auto_reconnect)
        };

        if auto_play_again {
            match phase {
                gameflow::WAITING_FOR_STATS => {
                    self.schedule_play_again(Duration::from_millis(10_000));
                }
                gameflow::PRE_END_OF_GAME => {
                    self.schedule_play_again(Duration::from_millis(3_250));
                }
                gameflow::END_OF_GAME => {
                    self.schedule_play_again(Duration::from_millis(1_575));
                }
                _ => self.cancel_play_again(),
            }
        } else {
            self.cancel_play_again();
        }

        if auto_reconnect && phase == gameflow::RECONNECT {
            self.schedule_reconnect(Duration::from_millis(10_000));
        } else {
            self.cancel_reconnect();
        }
    }

    async fn handle_ready_check(&mut self, ready_check: ReadyCheckState) {
        if ready_check.state != "InProgress" {
            self.cancel_accept();
            return;
        }
        let (auto_accept, delay_secs) = {
            let config = self.config.lock();
            (
                config.auto_accept_enabled,
                config.auto_accept_delay_secs.min(15) as u32,
            )
        };
        if !auto_accept {
            self.cancel_accept();
            return;
        }
        if self.accept_scheduled {
            return;
        }
        if delay_secs == 0 {
            if let Some(api) = &self.api {
                let _ = api.accept_ready_check().await;
            }
        } else {
            self.schedule_accept(Duration::from_secs(u64::from(delay_secs)));
        }
    }

    async fn handle_session_updated(&mut self, session: ChampSelectSession) {
        let bench = session.bench_ids();
        let (bench_changed, pick_canceled) = {
            let mut state = self.state.lock();
            let bench_changed = state.current_bench_ids != bench;
            if bench_changed {
                state.current_bench_ids = bench.clone();
            }
            let pick_canceled = state
                .active_pick
                .is_some_and(|active| !bench.contains(&active.champion_id));
            if pick_canceled {
                state.cancel_pick_task();
            }
            (bench_changed, pick_canceled)
        };
        if pick_canceled {
            if let Some(token) = self.sniper_token.take() {
                token.cancel();
            }
        }
        if bench_changed || pick_canceled {
            let mut view_model = self.view_model_tx.borrow().clone();
            if bench_changed {
                view_model.bench_champion_ids = bench;
            }
            if pick_canceled {
                view_model.hud2_selected_slot = None;
            }
            self.send_vm(view_model);
        }

        let should_analyze = {
            let mut state = self.state.lock();
            if !state.premade_analysis_done {
                state.premade_analysis_done = true;
                true
            } else {
                false
            }
        };

        let _ = self.session_tx.send(Some(session.clone()));
        if should_analyze && self.config.lock().premade_champ_select {
            self.start_champ_select_scout(session).await;
        }
    }

    async fn handle_tray_action(&mut self, action: TrayAction) {
        match action {
            TrayAction::ToggleAutoAccept => {
                let auto_accept_enabled = {
                    let mut config = self.config.lock();
                    config.auto_accept_enabled = !config.auto_accept_enabled;
                    info!("配置更新: 自动接受对局 -> {}", config.auto_accept_enabled);
                    config.save();
                    config.auto_accept_enabled
                };
                if !auto_accept_enabled {
                    self.cancel_accept();
                }
                let mut view_model = self.view_model_tx.borrow().clone();
                view_model.auto_accept_enabled = auto_accept_enabled;
                self.send_vm(view_model);
            }
            TrayAction::ToggleAutoHonor => {
                let auto_honor_skip = {
                    let mut config = self.config.lock();
                    config.auto_honor_skip = !config.auto_honor_skip;
                    info!("配置更新: 自动跳过点赞 -> {}", config.auto_honor_skip);
                    config.save();
                    config.auto_honor_skip
                };
                let mut view_model = self.view_model_tx.borrow().clone();
                view_model.auto_honor_skip = auto_honor_skip;
                self.send_vm(view_model);
            }
            TrayAction::ToggleAutoPlayAgain => {
                let auto_play_again = {
                    let mut config = self.config.lock();
                    config.auto_play_again = !config.auto_play_again;
                    info!("配置更新: 自动返回房间 -> {}", config.auto_play_again);
                    config.save();
                    config.auto_play_again
                };
                if !auto_play_again {
                    self.cancel_play_again();
                }
                let mut view_model = self.view_model_tx.borrow().clone();
                view_model.auto_play_again = auto_play_again;
                self.send_vm(view_model);
            }
            TrayAction::ToggleAutoReconnect => {
                let auto_reconnect = {
                    let mut config = self.config.lock();
                    config.auto_reconnect = !config.auto_reconnect;
                    info!("配置更新: 自动重连 -> {}", config.auto_reconnect);
                    config.save();
                    config.auto_reconnect
                };
                if !auto_reconnect {
                    self.cancel_reconnect();
                }
                let mut view_model = self.view_model_tx.borrow().clone();
                view_model.auto_reconnect = auto_reconnect;
                self.send_vm(view_model);
            }
            TrayAction::ToggleChampionData => {
                let champion_data = {
                    let mut config = self.config.lock();
                    config.champion_data = !config.champion_data;
                    info!("配置更新: 英雄胜率/梯度 -> {}", config.champion_data);
                    config.save();
                    config.champion_data
                };
                let mut view_model = self.view_model_tx.borrow().clone();
                view_model.champion_data = champion_data;
                self.send_vm(view_model);
            }
            TrayAction::TogglePremadeChamp => {
                let is_disabled = {
                    let mut config = self.config.lock();
                    config.premade_champ_select = !config.premade_champ_select;
                    info!("配置更新: 选人组黑分析 -> {}", config.premade_champ_select);
                    config.save();
                    !config.premade_champ_select
                };

                if is_disabled {
                    if let Some(token) = self.scout_token.take() {
                        token.cancel();
                    }
                    self.reset_scout_results();
                }
                let mut view_model = self.view_model_tx.borrow().clone();
                view_model.premade_champ_select = !is_disabled;
                if is_disabled {
                    view_model.hud1_lines.clear();
                }
                self.send_vm(view_model);
            }
            TrayAction::ToggleMemoryMonitor => {
                let memory_monitor = {
                    let mut config = self.config.lock();
                    config.memory_monitor = !config.memory_monitor;
                    info!("配置更新: 内存监控重载 -> {}", config.memory_monitor);
                    config.save();
                    config.memory_monitor
                };
                let mut view_model = self.view_model_tx.borrow().clone();
                view_model.memory_monitor = memory_monitor;
                self.send_vm(view_model);
            }
            TrayAction::Exit => {
                info!("执行程序退出...");
                let _ = self.event_tx.send(AppEvent::Quit).await;
            }
            TrayAction::FixWindow => {
                if let Some(api) = &self.api {
                    if let Ok(zoom) = api.get_riotclient_zoom_scale().await {
                        self.window.fix_lcu_window(zoom, true);
                    }
                }
            }
            TrayAction::ReloadUx => {
                if let Some(api) = &self.api {
                    let _ = api.reload_ux().await;
                }
            }
            TrayAction::PlayAgain => {
                if let Some(api) = &self.api {
                    let _ = api.play_again().await;
                }
            }
            TrayAction::FindForgottenLoot => {
                if let Some(api) = &self.api {
                    let loot_api = api.clone();
                    let loot_ui = self.ui.clone();
                    self.tasks.spawn(async move {
                        handlers::handle_find_forgotten_loot(loot_api, loot_ui).await;
                    });
                }
            }
        }
    }

    async fn handle_bench_click(&mut self, slot: usize, champion_id: i64) {
        let action = {
            let mut state = self.state.lock();
            let Some(current_champion_id) = state.current_bench_ids.get(slot).copied() else {
                return;
            };
            if current_champion_id != champion_id {
                return;
            }
            let already_selected = state
                .active_pick
                .is_some_and(|active| active.champion_id == champion_id);
            if already_selected {
                state.cancel_pick_task();
                None
            } else {
                state.active_pick = Some(ActivePick { slot, champion_id });
                Some(CancellationToken::new())
            }
        };

        if let Some(token) = self.sniper_token.take() {
            token.cancel();
        }

        let mut view_model = self.view_model_tx.borrow().clone();
        match action {
            None => {
                view_model.hud2_selected_slot = None;
            }
            Some(token) => {
                if let Some(api) = &self.api {
                    self.sniper_token = Some(token.clone());
                    view_model.hud2_selected_slot = Some(slot);
                    let sniper = SniperService::new(api.clone(), self.event_tx.clone());
                    let session_rx = self.session_tx.subscribe();
                    self.tasks.spawn(async move {
                        sniper
                            .run_sniping(champion_id, slot, token, session_rx)
                            .await;
                    });
                } else {
                    self.state.lock().cancel_pick_task();
                    view_model.hud2_selected_slot = None;
                }
            }
        }
        self.send_vm(view_model);
    }

    async fn start_ingame_scout(&mut self) {
        let (enabled, options) = {
            let config = self.config.lock();
            (
                config.premade_ingame,
                ScoutOptions {
                    threshold: config.premade_threshold,
                    history_count: config.history_count,
                    champion_data_enabled: config.champion_data,
                    champion_data_mode: config.champion_data_mode,
                    champion_data_source: config.champion_data_source,
                },
            )
        };
        if let (Some(api), true) = (&self.api, enabled) {
            if let Some(token) = self.scout_token.take() {
                token.cancel();
            }
            let token = CancellationToken::new();
            self.scout_token = Some(token.clone());

            let scout_api = api.clone();
            let scout_event_sender = self.event_tx.clone();
            let champion_data = self.champion_data.clone();
            self.tasks.spawn(async move {
                if let Ok(session) = scout_api.get_gameflow_session().await {
                    let game_mode = session
                        .data()
                        .queue
                        .as_ref()
                        .and_then(|queue| queue.game_mode.clone());
                    let summoner = scout_api.get_current_summoner().await.unwrap_or_default();
                    let my_puuid = summoner
                        .get("puuid")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_owned();
                    let champion_names = scout_api
                        .get_champion_id_name_map()
                        .await
                        .unwrap_or_default();
                    let snapshot = premade::extract_teams_from_gameflow_session(
                        &session,
                        &my_puuid,
                        &champion_names,
                    );

                    if !snapshot.my_team.is_empty() {
                        let scout = ScoutService::new(scout_api, scout_event_sender, champion_data);
                        scout
                            .execute_full_scout(snapshot, options, game_mode, token)
                            .await;
                    }
                }
            });
        }
    }

    async fn start_champ_select_scout(&mut self, session: ChampSelectSession) {
        let (enabled, options) = {
            let config = self.config.lock();
            (
                config.premade_champ_select,
                ScoutOptions {
                    threshold: config.premade_threshold,
                    history_count: config.history_count,
                    champion_data_enabled: config.champion_data,
                    champion_data_mode: config.champion_data_mode,
                    champion_data_source: config.champion_data_source,
                },
            )
        };
        if let (Some(api), true) = (&self.api, enabled) {
            if let Some(token) = self.scout_token.take() {
                token.cancel();
            }
            let token = CancellationToken::new();
            self.scout_token = Some(token.clone());

            let scout_api = api.clone();
            let scout_event_sender = self.event_tx.clone();
            let champion_data = self.champion_data.clone();
            self.tasks.spawn(async move {
                let mut snapshot = premade::extract_teams_from_session(&session);
                // 选人阶段的敌方数据不在本地客户端，只分析我方。
                snapshot.their_team.clear();

                if !snapshot.my_team.is_empty() {
                    let game_mode =
                        scout_api
                            .get_gameflow_session()
                            .await
                            .ok()
                            .and_then(|gameflow| {
                                gameflow
                                    .data()
                                    .queue
                                    .as_ref()
                                    .and_then(|queue| queue.game_mode.clone())
                            });
                    let scout = ScoutService::new(scout_api, scout_event_sender, champion_data);
                    scout
                        .execute_full_scout(snapshot, options, game_mode, token)
                        .await;
                }
            });
        }
    }

    async fn handle_end_of_game(&mut self) {
        if let (Some(api), true) = (&self.api, self.config.lock().auto_honor_skip) {
            let honor_api = api.clone();
            self.tasks.spawn(async move {
                sleep(Duration::from_secs(2)).await;
                let _ = honor_api.skip_honor_vote().await;
            });
        }
    }

    /// 结算前序列事件：随自动返回开关完成 `missions-celebration`。
    fn handle_pre_end_of_game_sequence(&mut self, name: String) {
        if name != "missions-celebration" || !self.config.lock().auto_play_again {
            return;
        }
        if let Some(api) = &self.api {
            let api = api.clone();
            self.tasks.spawn(async move {
                let _ = api.complete_pre_end_of_game_sequence(&name).await;
            });
        }
    }

    fn schedule_hide(&mut self, after: Duration) {
        self.hide_generation = self.hide_generation.wrapping_add(1);
        self.spawn_timer(TimerId::HideHud, after, self.hide_generation);
    }

    fn cancel_hide(&mut self) {
        self.hide_generation = self.hide_generation.wrapping_add(1);
    }

    fn schedule_accept(&mut self, after: Duration) {
        self.accept_generation = self.accept_generation.wrapping_add(1);
        self.accept_scheduled = true;
        self.spawn_timer(TimerId::AcceptReadyCheck, after, self.accept_generation);
    }

    fn cancel_accept(&mut self) {
        self.accept_generation = self.accept_generation.wrapping_add(1);
        self.accept_scheduled = false;
    }

    fn schedule_play_again(&mut self, after: Duration) {
        self.play_again_generation = self.play_again_generation.wrapping_add(1);
        self.spawn_timer(TimerId::PlayAgain, after, self.play_again_generation);
    }

    fn cancel_play_again(&mut self) {
        self.play_again_generation = self.play_again_generation.wrapping_add(1);
    }

    fn schedule_reconnect(&mut self, after: Duration) {
        self.reconnect_generation = self.reconnect_generation.wrapping_add(1);
        self.spawn_timer(TimerId::Reconnect, after, self.reconnect_generation);
    }

    fn cancel_reconnect(&mut self) {
        self.reconnect_generation = self.reconnect_generation.wrapping_add(1);
    }

    fn spawn_timer(&self, id: TimerId, after: Duration, generation: u64) {
        let deadline = Instant::now() + after;
        let event_tx = self.event_tx.clone();
        let shutdown = self.shutdown.clone();
        self.tasks.spawn(async move {
            tokio::select! {
                _ = shutdown.cancelled() => {}
                _ = sleep_until(deadline) => {
                    let _ = event_tx.send(AppEvent::TimerFired { id, generation }).await;
                }
            }
        });
    }

    async fn handle_timer_fired(&mut self, id: TimerId, generation: u64) {
        match id {
            TimerId::HideHud => {
                if generation != self.hide_generation {
                    return;
                }
                self.cancel_hide();
                let mut view_model = self.view_model_tx.borrow().clone();
                if view_model.hud1_visible {
                    view_model.hud1_visible = false;
                    self.send_vm(view_model);
                }
            }
            TimerId::AcceptReadyCheck => {
                if generation != self.accept_generation {
                    return;
                }
                self.accept_scheduled = false;
                if let Some(api) = &self.api {
                    let _ = api.accept_ready_check().await;
                }
            }
            TimerId::PlayAgain => {
                if generation != self.play_again_generation {
                    return;
                }
                if let Some(api) = &self.api {
                    info!("结算阶段自动返回房间");
                    let _ = api.play_again().await;
                }
            }
            TimerId::Reconnect => {
                if generation != self.reconnect_generation {
                    return;
                }
                if let Some(api) = &self.api {
                    info!("尝试自动重连");
                    let _ = api.reconnect().await;
                }
            }
        }
    }

    async fn handle_scout_result(
        &mut self,
        puuid: String,
        content: String,
        grade: Option<String>,
        target: ScoutTarget,
    ) {
        match target {
            ScoutTarget::Premade => self.premade_message = content,
            ScoutTarget::MyTeam => {
                self.my_scores.insert(puuid, ScoreLine { content, grade });
            }
            ScoutTarget::EnemyTeam => {
                self.their_scores
                    .insert(puuid, ScoreLine { content, grade });
            }
        }

        let mut rows = Vec::new();
        if !self.premade_message.is_empty() {
            for line in self.premade_message.lines() {
                let kind = if line.is_empty() {
                    HudRowKind::Info
                } else {
                    HudRowKind::Premade
                };
                rows.push(HudRow {
                    text: line.to_string(),
                    kind,
                });
            }
            rows.push(HudRow {
                text: String::new(),
                kind: HudRowKind::Info,
            });
        }
        if !self.my_scores.is_empty() {
            rows.push(HudRow {
                text: "[我方评分]".to_string(),
                kind: HudRowKind::MyTeamHeader,
            });
            let mut my_lines: Vec<&ScoreLine> = self.my_scores.values().collect();
            my_lines.sort_by(|left, right| left.content.cmp(&right.content));
            for line in my_lines {
                rows.push(HudRow {
                    text: line.content.clone(),
                    kind: HudRowKind::Score {
                        enemy: false,
                        grade: line.grade.clone(),
                    },
                });
            }
        }
        if !self.their_scores.is_empty() {
            rows.push(HudRow {
                text: String::new(),
                kind: HudRowKind::Info,
            });
            rows.push(HudRow {
                text: "[敌方评分]".to_string(),
                kind: HudRowKind::EnemyTeamHeader,
            });
            let mut their_lines: Vec<&ScoreLine> = self.their_scores.values().collect();
            their_lines.sort_by(|left, right| left.content.cmp(&right.content));
            for line in their_lines {
                rows.push(HudRow {
                    text: line.content.clone(),
                    kind: HudRowKind::Score {
                        enemy: true,
                        grade: line.grade.clone(),
                    },
                });
            }
        }

        let mut view_model = self.view_model_tx.borrow().clone();
        view_model.hud1_lines = rows;
        self.send_vm(view_model);
    }

    async fn toggle_hud1(&mut self) {
        let mut view_model = self.view_model_tx.borrow().clone();
        view_model.hud1_visible = !view_model.hud1_visible;

        if view_model.hud1_visible {
            let phase = &view_model.current_phase;
            let is_in_game = phase == gameflow::IN_PROGRESS
                || phase == gameflow::GAME_START
                || phase == gameflow::RECONNECT;
            if is_in_game {
                self.schedule_hide(Duration::from_secs(30));
            } else {
                self.cancel_hide();
            }
        } else {
            self.cancel_hide();
        }
        self.send_vm(view_model);
    }

    async fn update_window_rect(
        &mut self,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        zoom_scale: f64,
    ) {
        let mut view_model = self.view_model_tx.borrow().clone();
        if view_model.lcu_rect.x != x
            || view_model.lcu_rect.y != y
            || view_model.lcu_rect.width != width
            || view_model.lcu_rect.height != height
        {
            view_model.lcu_rect.x = x;
            view_model.lcu_rect.y = y;
            view_model.lcu_rect.width = width;
            view_model.lcu_rect.height = height;
            view_model.zoom_scale = zoom_scale;
            self.send_vm(view_model);
        }
    }
}
