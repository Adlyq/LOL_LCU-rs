//! 板凳席循环抢英雄服务。

use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::app::event::AppEvent;
use crate::lcu::api::LcuClient;
use crate::lcu::dto::ChampSelectSession;

pub struct SniperService {
    api: LcuClient,
    event_tx: mpsc::Sender<AppEvent>,
}

impl SniperService {
    pub fn new(api: LcuClient, event_tx: mpsc::Sender<AppEvent>) -> Self {
        Self { api, event_tx }
    }

    pub async fn run_sniping(
        &self,
        champion_id: i64,
        slot: usize,
        token: CancellationToken,
        mut session_rx: watch::Receiver<Option<ChampSelectSession>>,
    ) {
        let api = self.api.clone();
        let event_tx = self.event_tx.clone();

        info!("[Sniper] 启动抢英雄任务: ID={champion_id}, Slot={slot}");
        let mut missing_bench = 0usize;
        let mut poll_errors = 0usize;

        loop {
            if token.is_cancelled() {
                break;
            }

            // 优先使用 WebSocket 推送的最新选人会话，避免只看轮询结果。
            {
                let session = session_rx.borrow();
                if let Some(session) = session.as_ref() {
                    if session.local_player().and_then(|player| player.champion_id)
                        == Some(champion_id)
                    {
                        info!("[Sniper] 成功抢到英雄！");
                        break;
                    }
                    if session.bench_ids().contains(&champion_id) {
                        missing_bench = 0;
                    } else {
                        missing_bench += 1;
                        if missing_bench >= 2 {
                            warn!("[Sniper] 英雄已消失");
                            break;
                        }
                    }
                }
            }

            // 1. 尝试交换
            let _ = api.swap_bench_champion(champion_id).await;

            // 2. 等待会话推送或 300ms 兜底轮询
            let session_changed = tokio::select! {
                _ = sleep(Duration::from_millis(300)) => false,
                changed = session_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    true
                }
                _ = token.cancelled() => break,
            };
            if session_changed {
                // 事件只用于提前结束；交换本身仍保持 300ms 最小间隔，避免高频 PATCH。
                {
                    let session = session_rx.borrow();
                    if let Some(session) = session.as_ref() {
                        if session.local_player().and_then(|player| player.champion_id)
                            == Some(champion_id)
                        {
                            info!("[Sniper] 成功抢到英雄！");
                            break;
                        }
                        if session.bench_ids().contains(&champion_id) {
                            missing_bench = 0;
                        } else {
                            missing_bench += 1;
                            if missing_bench >= 2 {
                                warn!("[Sniper] 英雄已消失");
                                break;
                            }
                        }
                    }
                }
                tokio::select! {
                    _ = sleep(Duration::from_millis(300)) => {}
                    _ = token.cancelled() => break,
                }
                continue;
            }

            // 3. 兜底检查状态
            match api.get_champ_select_session_typed().await {
                Ok(session) => {
                    poll_errors = 0;
                    if session.local_player().and_then(|player| player.champion_id)
                        == Some(champion_id)
                    {
                        info!("[Sniper] 成功抢到英雄！");
                        break;
                    }
                    if session.bench_ids().contains(&champion_id) {
                        missing_bench = 0;
                    } else {
                        missing_bench += 1;
                        if missing_bench >= 2 {
                            warn!("[Sniper] 英雄已消失");
                            break;
                        }
                    }
                }
                Err(_) => {
                    poll_errors += 1;
                    if poll_errors >= 3 {
                        warn!("[Sniper] 连续读取选人会话失败，结束任务");
                        break;
                    }
                }
            }
        }

        info!("[Sniper] 抢英雄任务结束");
        let _ = event_tx
            .send(AppEvent::SniperFinished { champion_id })
            .await;
    }
}
