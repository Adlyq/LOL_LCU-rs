//! 战利品扫描与领取。

use std::fmt::Write;

use tracing::{debug, error, info};
use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDOK, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_OKCANCEL, MB_SETFOREGROUND,
};

use crate::lcu::api::LcuClient;
use crate::win::winapi;

pub async fn handle_find_forgotten_loot(api: LcuClient) {
    let loot_payload = match api.get_player_loot().await {
        Ok(v) => v,
        Err(e) => {
            error!("获取战利品失败: {e}");
            return;
        }
    };

    let Some(loots) = loot_payload.as_array() else {
        return;
    };
    let mut claimable = Vec::new();

    for loot in loots {
        let loot_id = loot.get("lootId").and_then(|v| v.as_str()).unwrap_or("");
        let count = loot.get("count").and_then(|v| v.as_i64()).unwrap_or(0);
        let loot_name = loot
            .get("localizedName")
            .and_then(|v| v.as_str())
            .or_else(|| loot.get("localizedDescription").and_then(|v| v.as_str()))
            .unwrap_or(loot_id);

        if count <= 0 {
            continue;
        }

        // 识别逻辑：匹配常见的可领取奖励前缀
        // 参考 Akari: CURRENCY_champion_faceoff, REWARD_..., CHEST_...
        let is_reward = loot_id.starts_with("REWARD_")
            || loot_id.contains("champion_faceoff")
            || loot_id.starts_with("CHEST_")
            || loot_id.contains("_REWARD");

        if is_reward {
            // 尝试寻找配方：Akari 常用的是 CHEST_generic_OPEN 或 REWARD_claim
            let recipe = if loot_id.starts_with("CHEST_") {
                "CHEST_generic_OPEN"
            } else {
                "REWARD_claim"
            };
            claimable.push((
                loot_id.to_owned(),
                loot_name.to_owned(),
                recipe.to_owned(),
                count,
            ));
        }
    }

    if claimable.is_empty() {
        // SAFETY: MessageBoxW 只读取以 NUL 结尾的 UTF-16 缓冲区，缓冲区在调用期间存活。
        unsafe {
            let text = winapi::to_wide("没有发现可领取的遗忘资源。");
            let caption = winapi::to_wide("战利品检查");
            MessageBoxW(
                HWND::default(),
                PCWSTR(text.as_ptr()),
                PCWSTR(caption.as_ptr()),
                MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
            );
        }
        return;
    }

    let mut loot_list = String::new();
    for (_, name, _, count) in &claimable {
        let _ = writeln!(loot_list, " - {name} (数量: {count})");
    }

    let message = format!("发现以下可领取资源：\n\n{loot_list}\n是否立即找回？");

    let confirm = {
        // SAFETY: MessageBoxW 只读取以 NUL 结尾的 UTF-16 缓冲区，缓冲区在调用期间存活。
        unsafe {
            let text = winapi::to_wide(&message);
            let caption = winapi::to_wide("找回遗忘的东西");
            let result = MessageBoxW(
                HWND::default(),
                PCWSTR(text.as_ptr()),
                PCWSTR(caption.as_ptr()),
                MB_OKCANCEL | MB_ICONQUESTION | MB_SETFOREGROUND,
            );
            result == IDOK
        }
    };

    if confirm {
        info!("正在开始找回战利品...");
        for (id, name, recipe, _) in claimable {
            debug!("正在领取: {} (ID: {}, 配方: {})", name, id, recipe);
            let _ = api.call_loot_recipe(&id, &recipe).await;
        }
        info!("找回任务执行完毕。");
    }
}
