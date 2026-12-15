//! 核心事件循环：唯一的业务决策与 `RuntimeState` 写入点。

use futures_util::future::join_all;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::fmt::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep, sleep_until, timeout, Instant};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::{debug, info, warn};

use crate::app::config::SharedConfig;
#[cfg(debug_assertions)]
use crate::app::event::DebugPhase;
use crate::app::event::{AppEvent, ScoutTarget, TimerId, TrayAction};
use crate::app::icons::IconService;
use crate::app::matches::MatchRepository;
use crate::app::ports::{UiPort, WindowPort};
use crate::app::scout::{ScoutOptions, ScoutService};
use crate::app::sniper::SniperService;
use crate::app::state::{ActivePick, RuntimeState};
use crate::app::viewmodel::{
    AugmentRarity, GameIcon, HudFontRole, HudRow, HudRowKind, ScoreRow, ScoreSection, ViewModel,
};
use crate::app::{augment_panel, handlers, last_match, premade, tasks};
use crate::lcu::api::{gameflow, LcuClient};
use crate::lcu::dto::{ChampSelectSession, LcuNotification, ReadyCheckState};
use crate::providers::champion_data::{ChampionDataService, ChampionDataSnapshot};
use crate::providers::static_data::{StaticData, StaticDataService};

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

#[expect(
    clippy::struct_excessive_bools,
    reason = "定时器与面板开关是相互独立的状态位，合并成 enum 会引入无效组合"
)]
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
    static_data: Arc<StaticDataService>,
    match_repository: Arc<MatchRepository>,
    icon_service: Arc<IconService>,
    static_data_cache: Option<Arc<StaticData>>,
    static_data_loading: bool,
    champion_snapshot: Option<Arc<ChampionDataSnapshot>>,
    current_champion_id: Option<i64>,
    augment_rarity: Option<AugmentRarity>,
    augment_generation: u64,
    last_match_loaded: bool,
    last_match_generation: u64,
    scout_generation: u64,
    scout_error: Option<String>,
    scout_running: bool,
    scout_retry_attempts: u32,
    scout_retry_generation: u64,
    #[cfg(debug_assertions)]
    last_match_data: Option<last_match::LastMatchData>,
    #[cfg(debug_assertions)]
    sim_phase: Option<DebugPhase>,
    #[cfg(debug_assertions)]
    sim_pending: Option<DebugPhase>,

    // 定时器代次：新调度/取消时递增，过期任务的事件会被忽略
    accept_generation: u64,
    accept_scheduled: bool,
    play_again_generation: u64,
    reconnect_generation: u64,

    // 缓存分析结果以便重新排序渲染
    premade_rows: Vec<HudRow>,
    my_scores: HashMap<String, ScoreRow>,
    their_scores: HashMap<String, ScoreRow>,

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
            view_model.hud_style = config.hud_style;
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
            static_data: StaticDataService::shared(),
            match_repository: MatchRepository::shared(),
            icon_service: IconService::shared(),
            static_data_cache: None,
            static_data_loading: false,
            champion_snapshot: None,
            current_champion_id: None,
            augment_rarity: None,
            augment_generation: 0,
            last_match_loaded: false,
            last_match_generation: 0,
            scout_generation: 0,
            scout_error: None,
            scout_running: false,
            scout_retry_attempts: 0,
            scout_retry_generation: 0,
            #[cfg(debug_assertions)]
            last_match_data: None,
            #[cfg(debug_assertions)]
            sim_phase: None,
            #[cfg(debug_assertions)]
            sim_pending: None,
            accept_generation: 0,
            accept_scheduled: false,
            play_again_generation: 0,
            reconnect_generation: 0,
            premade_rows: Vec::new(),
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
                    self.state.lock().reset_premade_status();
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

                    let window_fix_api = api;
                    let window_fix_token = lcu_token.clone();
                    let window_fix_port = self.window.clone();
                    self.tasks.spawn(async move {
                        tasks::window_fix_loop(window_fix_api, window_fix_port, window_fix_token)
                            .await;
                    });

                    let position_event_sender = self.event_tx.clone();
                    let position_token = lcu_token;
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
                    self.state.lock().reset_premade_status();
                    self.last_match_loaded = false;
                    self.last_match_generation = self.last_match_generation.wrapping_add(1);
                    self.augment_generation = self.augment_generation.wrapping_add(1);
                    self.match_repository.invalidate_all();
                    self.champion_snapshot = None;
                    self.current_champion_id = None;
                    self.static_data_loading = false;
                    self.reset_scout_results();
                    if let Some(token) = self.lcu_token.take() {
                        token.cancel();
                    }
                    self.stop_scout();
                    if let Some(token) = self.sniper_token.take() {
                        token.cancel();
                    }

                    self.champ_select_active.store(false, Ordering::Relaxed);
                    let _ = self.session_tx.send_replace(None);
                    self.state.lock().cancel_pick_task();
                    let mut view_model = self.view_model_tx.borrow().clone();
                    view_model.is_connected = false;
                    view_model.current_phase = "Disconnected".to_string();
                    view_model.hud1_title = "等待 LCU 连接...".to_string();
                    view_model.hud1_lines.clear();
                    view_model.score_sections.clear();
                    view_model.score_notice = None;
                    view_model.last_match_panel = None;
                    view_model.hud2_selected_slot = None;
                    view_model.bench_champion_ids.clear();
                    view_model.bench_labels.clear();
                    view_model.augment_panel_visible = false;
                    view_model.augment_table = None;
                    view_model.augment_lines.clear();
                    self.augment_rarity = None;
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
                AppEvent::HotKeyAugment(rarity) => {
                    self.handle_augment_hotkey(rarity);
                }
                AppEvent::TimerFired { id, generation } => {
                    self.handle_timer_fired(id, generation).await;
                }
                AppEvent::ScoutResult {
                    generation,
                    puuid,
                    rows,
                    target,
                } => {
                    self.handle_scout_result(generation, puuid, rows, target)
                        .await;
                }
                AppEvent::ScoutScore {
                    generation,
                    puuid,
                    row,
                    target,
                } => {
                    self.handle_scout_score(generation, puuid, row, target);
                }
                AppEvent::LastMatchIcons {
                    generation,
                    participant_id,
                    champion_icon,
                    items,
                } => {
                    self.handle_last_match_icons(generation, participant_id, champion_icon, items);
                }
                AppEvent::LastMatchFailed { generation } => {
                    self.handle_last_match_failed(generation);
                }
                AppEvent::LastMatch { generation, data } => {
                    if generation != self.last_match_generation {
                        return;
                    }
                    #[cfg(debug_assertions)]
                    let panel = {
                        self.last_match_data = Some(data.clone());
                        if let Some(phase) = self.sim_pending.take() {
                            self.apply_simulated_phase_data(phase).await;
                            return;
                        }
                        data.panel.clone()
                    };
                    #[cfg(not(debug_assertions))]
                    let panel = data.panel;
                    let phase = self.view_model_tx.borrow().current_phase.clone();
                    if !matches!(
                        phase.as_str(),
                        gameflow::LOBBY | gameflow::MATCHMAKING | gameflow::READY_CHECK
                    ) {
                        self.last_match_loaded = false;
                        return;
                    }
                    self.last_match_loaded = true;
                    let mut view_model = self.view_model_tx.borrow().clone();
                    view_model.hud1_title = panel.title.clone();
                    view_model.hud1_lines.clear();
                    view_model.score_sections.clear();
                    view_model.last_match_panel = Some(panel);
                    self.send_vm(view_model);
                }
                AppEvent::ScoutFinished { generation } => {
                    self.handle_scout_finished(generation).await;
                }
                AppEvent::ScoutNotice {
                    generation,
                    message,
                } => {
                    if generation != self.scout_generation {
                        return;
                    }
                    self.scout_error = message;
                    self.rebuild_hud();
                }
                AppEvent::ChampionData {
                    generation,
                    snapshot,
                } => {
                    if generation != self.scout_generation {
                        return;
                    }
                    self.champion_snapshot = Some(snapshot);
                    self.apply_champion_stats();
                    self.rebuild_hud();
                    if self.static_data_cache.is_none() && !self.static_data_loading {
                        self.static_data_loading = true;
                        let static_data = self.static_data.clone();
                        let event_tx = self.event_tx.clone();
                        self.tasks.spawn(async move {
                            if let Some(data) = static_data.get().await {
                                let _ = event_tx.send(AppEvent::StaticData(data)).await;
                            }
                        });
                    }
                }
                AppEvent::StaticData(data) => {
                    self.static_data_loading = false;
                    self.static_data_cache = Some(data);
                    self.rebuild_hud();
                }
                AppEvent::GameSession { champion_id } => {
                    if let Some(champion_id) = champion_id {
                        self.set_current_champion(Some(champion_id));
                    }
                }
                AppEvent::AugmentData {
                    generation,
                    champion_id,
                    rarity,
                    title,
                    table,
                    message,
                } => {
                    if generation != self.augment_generation
                        || self.current_champion_id != Some(champion_id)
                        || self.augment_rarity != Some(rarity)
                    {
                        return;
                    }
                    let mut view_model = self.view_model_tx.borrow().clone();
                    view_model.augment_title = title;
                    view_model.augment_table = table;
                    view_model.augment_lines = message.map_or_else(Vec::new, |message| {
                        vec![HudRow {
                            text: message,
                            kind: HudRowKind::Augment,
                            icons: Vec::new(),
                        }]
                    });
                    view_model.augment_panel_visible = true;
                    self.send_vm(view_model);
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

    fn ingame_scores_incomplete(&self) -> bool {
        let mut count = 0usize;
        for row in self.my_scores.values().chain(self.their_scores.values()) {
            count += 1;
            if row.score.is_none() {
                return true;
            }
        }
        count == 0
    }

    fn schedule_scout_retry(&mut self) {
        const MAX_SCOUT_RETRIES: u32 = 2;
        if self.scout_retry_attempts >= MAX_SCOUT_RETRIES {
            return;
        }
        self.scout_retry_attempts += 1;
        self.scout_retry_generation = self.scout_retry_generation.wrapping_add(1);
        let generation = self.scout_retry_generation;
        self.spawn_timer(TimerId::RetryScout, Duration::from_millis(1200), generation);
    }

    async fn handle_scout_finished(&mut self, generation: u64) {
        if generation != self.scout_generation {
            return;
        }
        self.scout_running = false;
        let phase = self.view_model_tx.borrow().current_phase.clone();
        if matches!(
            phase.as_str(),
            gameflow::GAME_START | gameflow::IN_PROGRESS | gameflow::RECONNECT
        ) && self.ingame_scores_incomplete()
        {
            self.schedule_scout_retry();
        }
    }

    fn reset_scout_results(&mut self) {
        self.premade_rows.clear();
        self.my_scores.clear();
        self.their_scores.clear();
        self.scout_error = None;
    }

    fn stop_scout(&mut self) {
        if let Some(token) = self.scout_token.take() {
            token.cancel();
        }
        self.scout_generation = self.scout_generation.wrapping_add(1);
        self.scout_running = false;
    }

    fn next_last_match_generation(&mut self) -> u64 {
        self.last_match_generation = self.last_match_generation.wrapping_add(1);
        self.last_match_generation
    }

    fn next_augment_generation(&mut self) -> u64 {
        self.augment_generation = self.augment_generation.wrapping_add(1);
        self.augment_generation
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
        #[cfg(debug_assertions)]
        if self.sim_phase.take().is_some() || self.sim_pending.take().is_some() {
            info!("真实阶段变化，退出调试模拟");
            self.stop_scout();
        }
        info!(
            "阶段状态转移: {} -> {}",
            self.view_model_tx.borrow().current_phase,
            phase
        );
        self.scout_retry_attempts = 0;
        self.scout_retry_generation = self.scout_retry_generation.wrapping_add(1);
        let mut view_model = self.view_model_tx.borrow().clone();
        view_model.current_phase = phase.clone();
        view_model.score_notice = None;

        if !matches!(
            phase.as_str(),
            gameflow::LOBBY | gameflow::MATCHMAKING | gameflow::READY_CHECK
        ) {
            self.last_match_generation = self.last_match_generation.wrapping_add(1);
        }
        self.champ_select_active
            .store(phase == gameflow::CHAMP_SELECT, Ordering::Relaxed);
        view_model.hud2_visible = phase == gameflow::CHAMP_SELECT;
        view_model.hud1_visible =
            !matches!(phase.as_str(), gameflow::IN_PROGRESS | gameflow::RECONNECT);

        // 1. 任务生命周期管理
        if phase != gameflow::CHAMP_SELECT {
            if let Some(token) = self.sniper_token.take() {
                debug!("正在取消抢人任务 (离开选人阶段)");
                token.cancel();
            }
            self.state.lock().cancel_pick_task();
            let _ = self.session_tx.send_replace(None);
            view_model.hud2_selected_slot = None;
            view_model.bench_champion_ids.clear();
            view_model.bench_labels.clear();
        }

        let is_in_game_process = phase == gameflow::CHAMP_SELECT
            || phase == gameflow::IN_PROGRESS
            || phase == gameflow::GAME_START
            || phase == gameflow::RECONNECT;
        if !is_in_game_process {
            debug!("正在取消战绩分析任务 (非游戏进程)");
            self.stop_scout();
            self.reset_scout_results();
            match phase.as_str() {
                gameflow::LOBBY | gameflow::MATCHMAKING | gameflow::READY_CHECK => {
                    if !self.last_match_loaded {
                        view_model.hud1_lines.clear();
                        view_model.score_sections.clear();
                        view_model.last_match_panel = None;
                    }
                    view_model.hud1_title = "上一局".to_string();
                    self.ensure_last_match();
                }
                gameflow::NONE => {
                    view_model.hud1_title = "已连接".to_string();
                    view_model.hud1_lines.clear();
                    view_model.score_sections.clear();
                    view_model.last_match_panel = None;
                    self.last_match_loaded = false;
                }
                _ => {
                    view_model.hud1_title = format!("阶段: {phase}");
                    view_model.hud1_lines.clear();
                    view_model.score_sections.clear();
                    view_model.last_match_panel = None;
                    view_model.hud1_visible = false;
                    self.last_match_loaded = false;
                }
            }
        } else {
            view_model.hud1_title = match phase.as_str() {
                gameflow::CHAMP_SELECT => "选人",
                gameflow::GAME_START => "对局加载",
                gameflow::IN_PROGRESS => "对局中",
                _ => "重连中",
            }
            .to_string();
        }

        {
            let mut state = self.state.lock();
            if phase != gameflow::CHAMP_SELECT && phase != gameflow::IN_PROGRESS {
                state.reset_premade_status();
                state.cancel_pick_task();
                view_model.hud2_selected_slot = None;
            }
        }

        if phase == gameflow::CHAMP_SELECT {
            self.last_match_loaded = false;
            self.stop_scout();
            self.state.lock().reset_premade_status();
            self.reset_scout_results();
            view_model.hud1_lines.clear();
            view_model.score_sections.clear();
            view_model.last_match_panel = None;
            view_model.hud1_visible = true;
        }

        let mut should_start_ingame_scout = false;
        if phase == gameflow::IN_PROGRESS || phase == gameflow::GAME_START {
            let should_analyze = {
                let mut state = self.state.lock();
                let first = !state.premade_ingame_done;
                state.premade_ingame_done = true;
                let missing_scores = self.my_scores.is_empty() || self.their_scores.is_empty();
                first || (phase == gameflow::IN_PROGRESS && missing_scores && !self.scout_running)
            };
            should_start_ingame_scout = should_analyze;
            view_model.hud1_visible = phase == gameflow::GAME_START;
        } else if phase == gameflow::PRE_END_OF_GAME || phase == gameflow::END_OF_GAME {
            self.handle_end_of_game().await;
        }

        if phase == gameflow::END_OF_GAME {
            self.match_repository.invalidate_all();
        }

        if phase != gameflow::IN_PROGRESS {
            view_model.augment_panel_visible = false;
            view_model.augment_table = None;
            view_model.augment_lines.clear();
            view_model.augment_title.clear();
            self.augment_generation = self.augment_generation.wrapping_add(1);
            self.augment_rarity = None;
        }

        self.apply_auto_gameflow_timers(&phase);

        self.send_vm(view_model);
        if should_start_ingame_scout {
            self.start_ingame_scout().await;
        }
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
        let phase = self.view_model_tx.borrow().current_phase.clone();
        if phase != gameflow::CHAMP_SELECT && phase != gameflow::NONE && !phase.is_empty() {
            return;
        }
        self.set_current_champion(session.local_player().and_then(|player| player.champion_id));
        let bench = session.bench_ids();
        let bench_changed = {
            let mut state = self.state.lock();
            let changed = state.current_bench_ids != bench;
            if changed {
                state.current_bench_ids = bench.clone();
            }
            changed
        };
        if bench_changed {
            let mut view_model = self.view_model_tx.borrow().clone();
            view_model.bench_champion_ids = bench;
            self.send_vm(view_model);
        }
        self.rebuild_hud();

        let should_analyze = {
            let mut state = self.state.lock();
            if !state.premade_analysis_done {
                state.premade_analysis_done = true;
                true
            } else {
                false
            }
        };

        let _ = self.session_tx.send_replace(Some(session.clone()));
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
                    self.stop_scout();
                    self.reset_scout_results();
                }
                let mut view_model = self.view_model_tx.borrow().clone();
                view_model.premade_champ_select = !is_disabled;
                if is_disabled {
                    view_model.hud1_lines.clear();
                    view_model.score_sections.clear();
                    view_model.score_notice = None;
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
            TrayAction::SetHudFont { role, size } => {
                let style = {
                    let mut config = self.config.lock();
                    match role {
                        HudFontRole::Title => config.hud_style.title_font_size = size,
                        HudFontRole::Score => config.hud_style.score_font_size = size,
                        HudFontRole::Line => config.hud_style.line_height = size,
                        HudFontRole::Bench => config.hud_style.bench_font_size = size,
                    }
                    config.normalize();
                    config.save();
                    config.hud_style
                };
                let mut view_model = self.view_model_tx.borrow().clone();
                view_model.hud_style = style;
                self.send_vm(view_model);
            }
            TrayAction::SetHudPalette(preset) => {
                let style = {
                    let mut config = self.config.lock();
                    config.hud_style.palette = preset.palette();
                    config.save();
                    config.hud_style
                };
                let mut view_model = self.view_model_tx.borrow().clone();
                view_model.hud_style = style;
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
            #[cfg(debug_assertions)]
            TrayAction::DebugPhase(phase) => {
                self.simulate_phase(phase).await;
            }
        }
    }

    #[cfg(debug_assertions)]
    async fn simulate_phase(&mut self, phase: DebugPhase) {
        use DebugPhase as P;

        self.sim_phase = Some(phase);
        self.sim_pending = None;
        self.stop_scout();
        if let Some(token) = self.sniper_token.take() {
            token.cancel();
        }
        self.state.lock().cancel_pick_task();
        self.reset_scout_results();
        self.current_champion_id = None;
        self.augment_generation = self.augment_generation.wrapping_add(1);
        self.augment_rarity = None;
        if self.last_match_data.is_none() {
            self.last_match_loaded = false;
        }

        let mut view_model = self.view_model_tx.borrow().clone();
        view_model.current_phase = phase.gameflow().to_owned();
        view_model.hud2_visible = phase == P::ChampSelect;
        view_model.hud1_visible = !matches!(phase, P::InProgress | P::Reconnect);
        view_model.hud1_lines.clear();
        view_model.score_sections.clear();
        view_model.score_notice = None;
        view_model.last_match_panel = None;
        view_model.augment_panel_visible = false;
        view_model.augment_table = None;
        view_model.augment_lines.clear();
        view_model.bench_champion_ids.clear();
        view_model.bench_labels.clear();
        view_model.hud2_selected_slot = None;

        match phase {
            P::None => {
                view_model.hud1_title = "已连接".to_owned();
            }
            P::Lobby | P::Matchmaking | P::ReadyCheck => {
                if let Some(data) = &self.last_match_data {
                    view_model.hud1_title = data.panel.title.clone();
                    view_model.last_match_panel = Some(data.panel.clone());
                } else {
                    view_model.hud1_title = "加载上一局…".to_owned();
                    self.sim_pending = Some(phase);
                }
            }
            P::ChampSelect | P::GameStart | P::InProgress => {
                view_model.hud1_title = match phase {
                    P::ChampSelect => "选人",
                    P::GameStart => "对局加载",
                    _ => "对局中",
                }
                .to_owned();
                if self.last_match_data.is_none() {
                    self.sim_pending = Some(phase);
                }
            }
            P::Reconnect => {
                view_model.hud1_title = "重连中".to_owned();
            }
            P::WaitingForStats | P::PreEndOfGame | P::EndOfGame | P::TerminatedInError => {
                view_model.hud1_title = format!("阶段: {}", phase.gameflow());
                view_model.hud1_visible = false;
            }
        }
        self.send_vm(view_model);

        if matches!(phase, P::ChampSelect | P::GameStart | P::InProgress) {
            if self.last_match_data.is_some() {
                self.apply_simulated_phase_data(phase).await;
            } else {
                self.ensure_last_match();
            }
        } else if self.sim_pending.is_some() {
            self.ensure_last_match();
        }
    }

    #[cfg(debug_assertions)]
    async fn apply_simulated_phase_data(&mut self, phase: DebugPhase) {
        use DebugPhase as P;
        let Some(data) = self.last_match_data.clone() else {
            return;
        };
        let mut view_model = self.view_model_tx.borrow().clone();
        view_model.current_phase = phase.gameflow().to_owned();
        if matches!(phase, P::Lobby | P::Matchmaking | P::ReadyCheck) {
            view_model.hud1_title = data.panel.title.clone();
            view_model.last_match_panel = Some(data.panel);
            self.send_vm(view_model);
            return;
        }
        self.current_champion_id = data
            .snapshot
            .my_team
            .iter()
            .find(|player| player.puuid == data.my_puuid)
            .and_then(|player| player.champion_id)
            .or(self.current_champion_id);
        if matches!(phase, P::ChampSelect | P::GameStart | P::InProgress) {
            view_model.bench_champion_ids = data
                .snapshot
                .my_team
                .iter()
                .filter_map(|player| player.champion_id)
                .collect();
            if phase == P::ChampSelect {
                view_model.hud2_selected_slot = Some(0);
            }
            self.send_vm(view_model);
            self.rebuild_hud();
            self.start_simulated_scout(data.snapshot, data.game_mode);
        } else {
            self.send_vm(view_model);
        }
    }

    #[cfg(debug_assertions)]
    fn start_simulated_scout(
        &mut self,
        snapshot: premade::TeamSnapshot,
        game_mode: Option<String>,
    ) {
        let Some(api) = self.api.clone() else {
            return;
        };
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
        if !enabled {
            return;
        }
        self.stop_scout();
        let generation = self.scout_generation;
        let token = CancellationToken::new();
        self.scout_token = Some(token.clone());
        self.scout_running = true;
        let event_tx = self.event_tx.clone();
        let finish_tx = self.event_tx.clone();
        let champion_data = self.champion_data.clone();
        let repository = self.match_repository.clone();
        let static_data = self.static_data.clone();
        let icons = self.icon_service.clone();
        self.tasks.spawn(async move {
            let scout =
                ScoutService::new(api, event_tx, champion_data, repository, static_data, icons);
            scout
                .execute_full_scout(snapshot, options, game_mode, token, generation)
                .await;
            let _ = finish_tx.send(AppEvent::ScoutFinished { generation }).await;
        });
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
        if !enabled {
            return;
        }
        let Some(api) = self.api.clone() else {
            return;
        };
        let Some((snapshot, game_mode, local_champion_id)) = self.fetch_ingame_snapshot(&api).await
        else {
            warn!("未能获取对局阵容，跳过战绩分析");
            if self.my_scores.is_empty() && self.their_scores.is_empty() {
                self.scout_error = Some("未获取到对局阵容，战绩加载失败".to_owned());
            } else if self.my_scores.is_empty() || self.their_scores.is_empty() {
                self.scout_error = Some("未获取到完整对局阵容，部分战绩未加载".to_owned());
            }
            self.schedule_scout_retry();
            self.rebuild_hud();
            return;
        };
        if let Some(champion_id) = local_champion_id {
            self.set_current_champion(Some(champion_id));
        }

        self.stop_scout();
        self.reset_scout_results();
        self.insert_placeholders(&snapshot);
        self.rebuild_hud();

        let generation = self.scout_generation;
        let token = CancellationToken::new();
        self.scout_token = Some(token.clone());
        self.scout_running = true;
        let event_tx = self.event_tx.clone();
        let finish_tx = self.event_tx.clone();
        let champion_data = self.champion_data.clone();
        let repository = self.match_repository.clone();
        let static_data = self.static_data.clone();
        let icons = self.icon_service.clone();
        self.tasks.spawn(async move {
            let scout =
                ScoutService::new(api, event_tx, champion_data, repository, static_data, icons);
            scout
                .execute_full_scout(snapshot, options, game_mode, token, generation)
                .await;
            let _ = finish_tx.send(AppEvent::ScoutFinished { generation }).await;
        });
    }

    async fn fetch_ingame_snapshot(
        &self,
        api: &LcuClient,
    ) -> Option<(premade::TeamSnapshot, Option<String>, Option<i64>)> {
        for attempt in 0..3 {
            if let Ok(session) = api.get_gameflow_session().await {
                let game_mode = session
                    .data()
                    .queue
                    .as_ref()
                    .and_then(|queue| queue.game_mode.clone());
                let summoner = api.get_current_summoner().await.unwrap_or_default();
                let my_puuid = summoner
                    .get("puuid")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_owned();
                let local_champion_id = session
                    .data()
                    .local_player
                    .as_ref()
                    .and_then(|player| player.champion_id)
                    .or_else(|| {
                        session
                            .data()
                            .player_champion_selections
                            .iter()
                            .find(|player| player.puuid.as_deref() == Some(my_puuid.as_str()))
                            .and_then(|player| player.champion_id)
                    });
                let champion_names = api.get_champion_id_name_map().await.unwrap_or_default();
                let snapshot = premade::extract_teams_from_gameflow_session(
                    &session,
                    &my_puuid,
                    &champion_names,
                );
                if !snapshot.my_team.is_empty() {
                    return Some((snapshot, game_mode, local_champion_id));
                }
            }
            if attempt < 2 {
                sleep(Duration::from_millis(300)).await;
            }
        }
        None
    }

    fn insert_placeholders(&mut self, snapshot: &premade::TeamSnapshot) {
        let names = self.static_data_cache.clone();
        for player in &snapshot.my_team {
            let champion_name = player.champion_id.map_or_else(String::new, |champion_id| {
                names.as_ref().map_or_else(String::new, |data| {
                    data.champion_name(champion_id).to_owned()
                })
            });
            self.my_scores.insert(
                player.puuid.clone(),
                ScoreRow::pending(
                    &player.display_name,
                    player.champion_id.unwrap_or(0),
                    champion_name,
                ),
            );
        }
        for player in &snapshot.their_team {
            let champion_name = player.champion_id.map_or_else(String::new, |champion_id| {
                names.as_ref().map_or_else(String::new, |data| {
                    data.champion_name(champion_id).to_owned()
                })
            });
            self.their_scores.insert(
                player.puuid.clone(),
                ScoreRow::pending(
                    &player.display_name,
                    player.champion_id.unwrap_or(0),
                    champion_name,
                ),
            );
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
        if enabled {
            let Some(api) = self.api.clone() else {
                return;
            };
            self.stop_scout();
            let generation = self.scout_generation;
            let token = CancellationToken::new();
            self.scout_token = Some(token.clone());
            self.scout_running = true;

            let scout_api = api;
            let scout_event_sender = self.event_tx.clone();
            let finish_tx = self.event_tx.clone();
            let champion_data = self.champion_data.clone();
            let match_repository = self.match_repository.clone();
            let static_data = self.static_data.clone();
            let icon_service = self.icon_service.clone();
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
                    let scout = ScoutService::new(
                        scout_api,
                        scout_event_sender,
                        champion_data,
                        match_repository,
                        static_data,
                        icon_service,
                    );
                    scout
                        .execute_full_scout(snapshot, options, game_mode, token, generation)
                        .await;
                }
                let _ = finish_tx.send(AppEvent::ScoutFinished { generation }).await;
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

    fn ensure_last_match(&mut self) {
        if self.last_match_loaded {
            return;
        }
        let Some(api) = self.api.clone() else {
            return;
        };
        self.last_match_loaded = true;
        let generation = self.next_last_match_generation();
        {
            let mut view_model = self.view_model_tx.borrow().clone();
            if view_model.last_match_panel.is_none() && view_model.hud1_lines.is_empty() {
                view_model.hud1_title = "上一局".to_owned();
                view_model.hud1_lines = vec![HudRow {
                    text: "加载中…".to_owned(),
                    kind: HudRowKind::Info,
                    icons: Vec::new(),
                }];
                self.send_vm(view_model);
            }
        }
        let static_data = self.static_data.clone();
        let match_repository = self.match_repository.clone();
        let icon_service = self.icon_service.clone();
        let event_tx = self.event_tx.clone();
        let history_count = self.config.lock().history_count;
        self.tasks.spawn(async move {
            if let Some((data, jobs)) =
                last_match::load(&api, &static_data, &match_repository, history_count).await
            {
                let _ = event_tx
                    .send(AppEvent::LastMatch { generation, data })
                    .await;
                let fetches = jobs.into_iter().map(|job| {
                    let api = api.clone();
                    let static_data = static_data.clone();
                    let icon_service = icon_service.clone();
                    let event_tx = event_tx.clone();
                    async move {
                        let (champion_icon, items) =
                            last_match::load_icons(&api, &static_data, &icon_service, &job).await;
                        let _ = event_tx
                            .send(AppEvent::LastMatchIcons {
                                generation,
                                participant_id: job.participant_id,
                                champion_icon,
                                items,
                            })
                            .await;
                    }
                });
                join_all(fetches).await;
            } else {
                let _ = event_tx
                    .send(AppEvent::LastMatchFailed { generation })
                    .await;
            }
        });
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
            TimerId::RetryScout => {
                if generation != self.scout_retry_generation {
                    return;
                }
                let phase = self.view_model_tx.borrow().current_phase.clone();
                if !matches!(
                    phase.as_str(),
                    gameflow::GAME_START | gameflow::IN_PROGRESS | gameflow::RECONNECT
                ) || self.scout_running
                {
                    return;
                }
                if self.ingame_scores_incomplete() {
                    info!("对局战绩不完整，重试加载");
                    self.start_ingame_scout().await;
                }
            }
        }
    }

    async fn handle_scout_result(
        &mut self,
        generation: u64,
        _puuid: String,
        rows: Vec<HudRow>,
        target: ScoutTarget,
    ) {
        if generation != self.scout_generation {
            return;
        }
        let phase = self.view_model_tx.borrow().current_phase.clone();
        if !matches!(
            phase.as_str(),
            gameflow::CHAMP_SELECT
                | gameflow::GAME_START
                | gameflow::IN_PROGRESS
                | gameflow::RECONNECT
        ) {
            return;
        }
        if target == ScoutTarget::Premade {
            self.premade_rows = rows;
            self.rebuild_hud();
        }
    }

    fn handle_scout_score(
        &mut self,
        generation: u64,
        puuid: String,
        mut row: ScoreRow,
        target: ScoutTarget,
    ) {
        if generation != self.scout_generation {
            return;
        }
        let phase = self.view_model_tx.borrow().current_phase.clone();
        if !matches!(
            phase.as_str(),
            gameflow::CHAMP_SELECT
                | gameflow::GAME_START
                | gameflow::IN_PROGRESS
                | gameflow::RECONNECT
        ) {
            return;
        }
        if row.champion_id > 0 {
            if let Some(snapshot) = &self.champion_snapshot {
                if let Some(stat) = snapshot.champion(row.champion_id) {
                    row.champion_win_rate = stat.win_rate;
                    row.champion_tier = stat.tier;
                }
            }
        }
        match target {
            ScoutTarget::MyTeam => {
                self.my_scores.insert(puuid, row);
            }
            ScoutTarget::EnemyTeam => {
                self.their_scores.insert(puuid, row);
            }
            ScoutTarget::Premade => {}
        }
        self.rebuild_hud();
    }

    fn apply_champion_stats(&mut self) {
        let Some(snapshot) = &self.champion_snapshot else {
            return;
        };
        for row in self
            .my_scores
            .values_mut()
            .chain(self.their_scores.values_mut())
        {
            if row.champion_id <= 0 {
                continue;
            }
            if let Some(stat) = snapshot.champion(row.champion_id) {
                row.champion_win_rate = stat.win_rate;
                row.champion_tier = stat.tier;
            }
        }
    }

    fn handle_last_match_failed(&mut self, generation: u64) {
        if generation != self.last_match_generation {
            return;
        }
        self.last_match_loaded = false;
        let mut view_model = self.view_model_tx.borrow().clone();
        if view_model.last_match_panel.is_none() {
            view_model.hud1_title = "上一局".to_owned();
            view_model.hud1_lines = vec![HudRow {
                text: "上一局数据加载失败".to_owned(),
                kind: HudRowKind::Info,
                icons: Vec::new(),
            }];
            self.send_vm(view_model);
        }
    }

    fn handle_last_match_icons(
        &mut self,
        generation: u64,
        participant_id: i64,
        champion_icon: Option<GameIcon>,
        items: Vec<GameIcon>,
    ) {
        if generation != self.last_match_generation {
            return;
        }
        let mut changed = false;
        let mut view_model = self.view_model_tx.borrow().clone();
        if let Some(panel) = &mut view_model.last_match_panel {
            if let Some(row) = panel
                .teams
                .iter_mut()
                .flat_map(|team| team.rows.iter_mut())
                .find(|row| row.participant_id == participant_id)
            {
                row.champion_icon = champion_icon;
                row.items = items;
                changed = true;
            }
        }
        if changed {
            #[cfg(debug_assertions)]
            if let Some(data) = &mut self.last_match_data {
                data.panel = view_model.last_match_panel.clone().unwrap_or_default();
            }
            self.send_vm(view_model);
        }
    }

    fn rebuild_hud(&mut self) {
        let phase = self.view_model_tx.borrow().current_phase.clone();
        let is_lobby = matches!(
            phase.as_str(),
            gameflow::LOBBY | gameflow::MATCHMAKING | gameflow::READY_CHECK
        );
        let mut rows = Vec::new();
        let mut sections = Vec::new();
        if let Some(row) = self.selected_champion_row() {
            rows.push(row);
        }
        if !self.premade_rows.is_empty() {
            rows.extend(self.premade_rows.iter().cloned());
            rows.push(HudRow {
                text: String::new(),
                kind: HudRowKind::Info,
                icons: Vec::new(),
            });
        }
        if !self.my_scores.is_empty() {
            let mut rows: Vec<ScoreRow> = self.my_scores.values().cloned().collect();
            rows.sort_by(|left, right| {
                right
                    .score
                    .unwrap_or(f64::MIN)
                    .total_cmp(&left.score.unwrap_or(f64::MIN))
            });
            sections.push(ScoreSection { enemy: false, rows });
        }
        if !self.their_scores.is_empty() {
            let mut rows: Vec<ScoreRow> = self.their_scores.values().cloned().collect();
            rows.sort_by(|left, right| {
                right
                    .score
                    .unwrap_or(f64::MIN)
                    .total_cmp(&left.score.unwrap_or(f64::MIN))
            });
            sections.push(ScoreSection { enemy: true, rows });
        }

        let in_game = matches!(
            phase.as_str(),
            gameflow::CHAMP_SELECT
                | gameflow::GAME_START
                | gameflow::IN_PROGRESS
                | gameflow::RECONNECT
        );
        let notice = if in_game {
            let mut failed = 0usize;
            let mut pending = 0usize;
            for row in self.my_scores.values().chain(self.their_scores.values()) {
                if row.failed {
                    failed += 1;
                } else if row.score.is_none() {
                    pending += 1;
                }
            }
            if failed > 0 {
                Some(format!("{failed} 名玩家战绩加载失败"))
            } else if let Some(error) = &self.scout_error {
                Some(error.clone())
            } else if pending > 0 {
                Some(format!("战绩加载中…（剩余 {pending} 人）"))
            } else {
                None
            }
        } else {
            None
        };

        let mut view_model = self.view_model_tx.borrow().clone();
        if !is_lobby {
            view_model.hud1_lines = rows;
        }
        view_model.score_sections = sections;
        view_model.score_notice = notice;
        view_model.bench_labels = self.bench_labels(&view_model.bench_champion_ids);
        self.send_vm(view_model);
    }

    fn set_current_champion(&mut self, champion_id: Option<i64>) {
        if self.current_champion_id == champion_id {
            return;
        }
        self.current_champion_id = champion_id;
        self.augment_generation = self.augment_generation.wrapping_add(1);
        self.augment_rarity = None;
        let mut view_model = self.view_model_tx.borrow().clone();
        view_model.augment_table = None;
        view_model.augment_lines.clear();
        view_model.augment_title.clear();
        view_model.augment_panel_visible = false;
        self.send_vm(view_model);
        self.rebuild_hud();
    }

    fn selected_champion_row(&self) -> Option<HudRow> {
        let champion_id = self.current_champion_id?;
        let stat = self.champion_snapshot.as_ref()?.champion(champion_id)?;
        let name = self
            .static_data_cache
            .as_ref()
            .map_or("", |data| data.champion_name(champion_id));
        let name = if name.is_empty() {
            format!("#{champion_id}")
        } else {
            name.to_owned()
        };
        let mut text = format!("[选中] {name}");
        if let Some(win_rate) = stat.win_rate {
            let _ = write!(text, " 胜率{:.0}%", win_rate * 100.0);
        }
        if let Some(tier) = stat.tier {
            let _ = write!(text, " T{tier}");
        }
        Some(HudRow {
            text,
            kind: HudRowKind::ChampionDetail,
            icons: Vec::new(),
        })
    }

    fn bench_labels(&self, champion_ids: &[i64]) -> Vec<String> {
        champion_ids
            .iter()
            .map(|champion_id| {
                let Some(stat) = self
                    .champion_snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.champion(*champion_id))
                else {
                    return String::new();
                };
                let mut label = String::new();
                if let Some(tier) = stat.tier {
                    let _ = write!(label, "T{tier} ");
                }
                if let Some(win_rate) = stat.win_rate {
                    let _ = write!(label, "{:.0}%", win_rate * 100.0);
                }
                label.trim().to_owned()
            })
            .collect()
    }

    fn handle_augment_hotkey(&mut self, rarity: AugmentRarity) {
        let generation = self.next_augment_generation();
        let visible = self.view_model_tx.borrow().augment_panel_visible;
        if visible && self.augment_rarity == Some(rarity) {
            self.augment_rarity = None;
            let mut view_model = self.view_model_tx.borrow().clone();
            view_model.augment_panel_visible = false;
            view_model.augment_table = None;
            view_model.augment_lines.clear();
            self.send_vm(view_model);
            return;
        }

        self.augment_rarity = Some(rarity);
        let mut view_model = self.view_model_tx.borrow().clone();
        view_model.augment_panel_visible = true;
        view_model.augment_title = format!("[海克斯] · {}", rarity.label());
        view_model.augment_table = None;
        view_model.augment_lines = vec![HudRow {
            text: "加载中…".to_owned(),
            kind: HudRowKind::Augment,
            icons: Vec::new(),
        }];
        self.send_vm(view_model);
        self.load_augment_panel(rarity, generation);
    }

    fn load_augment_panel(&mut self, rarity: AugmentRarity, generation: u64) {
        if self.api.is_none() {
            return;
        }
        let (source, count) = {
            let config = self.config.lock();
            (config.champion_data_source, config.augment_per_column)
        };
        let Some(champion_id) = self.current_champion_id else {
            let mut view_model = self.view_model_tx.borrow().clone();
            view_model.augment_title = format!("[海克斯] · {}", rarity.label());
            view_model.augment_table = None;
            view_model.augment_lines = vec![HudRow {
                text: "未获取到当前英雄".to_string(),
                kind: HudRowKind::Augment,
                icons: Vec::new(),
            }];
            self.send_vm(view_model);
            return;
        };
        let champion_data = self.champion_data.clone();
        let static_data = self.static_data.clone();
        let event_tx = self.event_tx.clone();
        self.tasks.spawn(async move {
            let (title, table, message) = augment_panel::load(
                &champion_data,
                &static_data,
                champion_id,
                source,
                rarity,
                count,
            )
            .await;
            let _ = event_tx
                .send(AppEvent::AugmentData {
                    generation,
                    champion_id,
                    rarity,
                    title,
                    table,
                    message,
                })
                .await;
        });
    }

    async fn toggle_hud1(&mut self) {
        let mut view_model = self.view_model_tx.borrow().clone();
        view_model.hud1_visible = !view_model.hud1_visible;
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
