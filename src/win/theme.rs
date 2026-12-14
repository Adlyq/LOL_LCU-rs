//! HUD 展示主题：颜色与字号集中在这里，UI 只做映射。

use windows::Win32::Foundation::COLORREF;

use lol_lcu_core::app::viewmodel::HudRowKind;

use crate::win::base;

/// HUD1 文字描边颜色。
pub fn outline() -> COLORREF {
    base::rgb(10, 10, 10)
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
pub fn bench_label() -> COLORREF {
    base::rgb(200, 220, 255)
}

/// HUD1 标题颜色。
pub fn title() -> COLORREF {
    base::rgb(0, 255, 0)
}

/// HUD1 行的颜色。
pub fn row_color(kind: &HudRowKind) -> COLORREF {
    match kind {
        HudRowKind::MyTeamHeader => base::rgb(100, 149, 237),
        HudRowKind::EnemyTeamHeader => base::rgb(255, 69, 0),
        HudRowKind::Premade | HudRowKind::Info => base::rgb(200, 200, 200),
        HudRowKind::LastMatch => base::rgb(210, 210, 210),
        HudRowKind::ChampionDetail => base::rgb(255, 215, 0),
        HudRowKind::Augment => base::rgb(160, 220, 255),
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

/// HUD2 槽位标签字号。
pub const BENCH_FONT_SIZE: i32 = 14;
/// HUD1 标题字号。
pub const TITLE_FONT_SIZE: i32 = 22;
/// HUD1 评分行字号。
pub const SCORE_FONT_SIZE: i32 = 20;
/// HUD1 行高。
pub const LINE_HEIGHT: i32 = 24;
/// HUD1 标题行高。
pub const TITLE_HEIGHT: i32 = 32;
/// HUD1 起始位置。
pub const HUD1_X: i32 = 10;
pub const HUD1_Y: i32 = 40;
