//! 找回遗忘的奖励：按 `LeagueAkari` 的 `Claim Tools` 领取待选奖励、任务奖励与活动轨道奖励。

use std::fmt::Write;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::{info, warn};

use crate::app::ports::UiPort;
use crate::lcu::api::{LcuApiError, LcuClient};
use crate::lcu::dto::{Mission, RewardGrant};

pub async fn handle_find_forgotten_loot(api: LcuClient, ui: Arc<dyn UiPort>) {
    let grants: Vec<RewardGrant> = match api.get_reward_grants(Some("PENDING_SELECTION")).await {
        Ok(grants) => grants
            .into_iter()
            .filter(|grant| {
                grant.info.status == "PENDING_SELECTION"
                    && !grant.info.id.is_empty()
                    && !grant.reward_group.rewards.is_empty()
            })
            .collect(),
        Err(error) => {
            warn!("获取待选奖励失败: {error}");
            Vec::new()
        }
    };
    let missions: Vec<Mission> = match api.get_missions().await {
        Ok(missions) => missions
            .into_iter()
            .filter(|mission| mission.status == "SELECT_REWARDS" && !mission.rewards.is_empty())
            .collect(),
        Err(error) => {
            warn!("获取任务列表失败: {error}");
            Vec::new()
        }
    };
    let events = match api.get_event_hub_events().await {
        Ok(events) => events
            .into_iter()
            .filter(|event| {
                event.event_info.unclaimed_reward_count.unwrap_or(0) > 0
                    && !event.event_id.is_empty()
            })
            .collect::<Vec<_>>(),
        Err(error) => {
            warn!("获取活动列表失败: {error}");
            Vec::new()
        }
    };

    if grants.is_empty() && missions.is_empty() && events.is_empty() {
        ui.notify("找回遗忘的东西", "没有发现可领取的遗忘奖励。");
        return;
    }

    let unclaimed_events: i64 = events
        .iter()
        .filter_map(|event| event.event_info.unclaimed_reward_count)
        .sum();
    let message = format!(
        "发现可领取奖励：\n\n - 待选奖励：{} 项\n - 任务奖励：{} 项\n - 活动奖励：{} 项（共 {} 个）\n\n是否立即领取？",
        grants.len(),
        missions.len(),
        events.len(),
        unclaimed_events
    );
    if !ui.confirm("找回遗忘的东西", &message) {
        return;
    }

    info!(
        "开始领取遗忘奖励: 待选 {} 项, 任务 {} 项, 活动 {} 项",
        grants.len(),
        missions.len(),
        events.len()
    );

    let mut failures = Vec::new();
    let mut claimed_grants = 0usize;
    for grant in &grants {
        match claim_grant(&api, grant).await {
            Ok(()) => claimed_grants += 1,
            Err(error) => failures.push(format!("待选奖励 {}: {error}", grant.info.id)),
        }
    }

    let mut claimed_missions = 0usize;
    for mission in &missions {
        match claim_mission(&api, mission).await {
            Ok(()) => claimed_missions += 1,
            Err(error) => failures.push(format!("任务 {}: {error}", mission.id)),
        }
    }

    let mut claimed_events = 0usize;
    for event in &events {
        match api.claim_event_reward_track(&event.event_id).await {
            Ok(()) => claimed_events += 1,
            Err(error) => failures.push(format!("活动 {}: {error}", event.event_id)),
        }
    }

    let mut summary = format!(
        "领取完成：\n\n待选奖励 {claimed_grants}/{} 项\n任务奖励 {claimed_missions}/{} 项\n活动奖励 {claimed_events}/{} 项",
        grants.len(),
        missions.len(),
        events.len()
    );
    if !failures.is_empty() {
        summary.push_str("\n\n失败项：\n");
        for failure in failures.iter().take(5) {
            summary.push_str(" - ");
            summary.push_str(failure);
            summary.push('\n');
        }
        if failures.len() > 5 {
            let _ = write!(summary, " - ...以及另外 {} 项", failures.len() - 5);
        }
    }
    info!("{summary}");
    ui.notify("找回遗忘的东西", &summary);
}

async fn claim_grant(api: &LcuClient, grant: &RewardGrant) -> Result<(), LcuApiError> {
    let count = grant
        .reward_group
        .selection_strategy_config
        .as_ref()
        .and_then(|config| config.max_selections_allowed)
        .unwrap_or(1)
        .max(1);
    let reward_ids: Vec<String> = grant
        .reward_group
        .rewards
        .iter()
        .map(|reward| reward.id.clone())
        .filter(|id| !id.is_empty())
        .collect();
    let selections = choose_random(&reward_ids, count);
    api.select_reward_grant(&grant.info.id, &grant.reward_group.id, &selections)
        .await
}

async fn claim_mission(api: &LcuClient, mission: &Mission) -> Result<(), LcuApiError> {
    let count = mission
        .reward_strategy
        .as_ref()
        .and_then(|strategy| strategy.select_max_group_count)
        .unwrap_or(1)
        .max(1);
    let groups: Vec<String> = mission
        .rewards
        .iter()
        .map(|reward| reward.reward_group.clone())
        .filter(|group| !group.is_empty())
        .collect();
    let chosen = choose_random(&groups, count);
    api.put_player_mission(&mission.id, &chosen).await
}

/// 与 Akari 的 `ChoiceMaker` 一致：等权重随机选取 `count` 个不重复项。
fn choose_random<T: Clone>(items: &[T], count: usize) -> Vec<T> {
    let count = count.min(items.len());
    if count == 0 {
        return Vec::new();
    }
    if count == items.len() {
        return items.to_vec();
    }

    let mut indices: Vec<usize> = (0..items.len()).collect();
    let mut seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0x9e37_79b9_7f4a_7c15, |duration| duration.as_nanos() as u64)
        ^ 0x9e37_79b9_7f4a_7c15;
    let mut chosen = Vec::with_capacity(count);
    for _ in 0..count {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let index = (seed as usize) % indices.len();
        chosen.push(items[indices.swap_remove(index)].clone());
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::choose_random;

    #[test]
    fn choose_random_respects_count_and_uniqueness() {
        let items = vec![1, 2, 3, 4];
        let chosen = choose_random(&items, 2);
        assert_eq!(chosen.len(), 2, "应选出指定数量");
        assert_ne!(chosen[0], chosen[1], "不应重复选择同一项");
        assert!(choose_random(&items, 0).is_empty());
        assert_eq!(choose_random(&items, 10).len(), 4, "超出数量时返回全部");
    }
}
