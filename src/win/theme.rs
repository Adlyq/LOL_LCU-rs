//! HUD 展示主题：颜色与字号集中在这里，UI 只做映射。

use windows::Win32::Foundation::COLORREF;

use lol_lcu_core::app::viewmodel::{HudRowKind, HudStyle};

use crate::win::base;

fn color(rgb: [u8; 3]) -> COLORREF {
    base::rgb(rgb[0], rgb[1], rgb[2])
}

/// HUD1 文字描边颜色。
pub fn outline(style: &HudStyle) -> COLORREF {
    color(style.palette.outline)
}

/// HUD2 容器边框颜色。
pub fn bench_border() -> COLORREF {
    base::rgb(128, 128, 128)
}

/// HUD2 槽位边框颜色。
pub fn bench_slot() -> COLORREF {
    base::rgb(160, 160, 160)
}

/// HUD2 槽位标签颜色。
pub fn bench_label(style: &HudStyle) -> COLORREF {
    color(style.palette.bench_label)
}

/// HUD1 标题颜色。
pub fn title(style: &HudStyle) -> COLORREF {
    color(style.palette.title)
}

/// HUD1 行的颜色。
pub fn row_color(kind: &HudRowKind, style: &HudStyle) -> COLORREF {
    match kind {
        HudRowKind::MyTeamHeader => color(style.palette.my_team),
        HudRowKind::EnemyTeamHeader => color(style.palette.enemy_team),
        HudRowKind::Premade | HudRowKind::Info | HudRowKind::LastMatch => color(style.palette.text),
        HudRowKind::ChampionDetail => color(style.palette.accent),
        HudRowKind::Augment => color(style.palette.bench_label),
        HudRowKind::Score { grade, .. } => score_color(grade.as_deref()),
    }
}

fn score_color(grade: Option<&str>) -> COLORREF {
    match grade {
        Some("通天代") => base::rgb(255, 215, 0),
        Some("小代") => base::rgb(255, 100, 255),
        Some("上等马") => base::rgb(255, 80, 80),
        Some("中等马") => base::rgb(100, 255, 100),
        Some(_) => base::rgb(200, 200, 200),
        None => base::rgb(120, 120, 120),
    }
}

/// HUD1 起始位置。
pub const HUD1_X: i32 = 10;
pub const HUD1_Y: i32 = 40;
