//! HUD1: 左上角信息面板。

use std::{ptr, slice};

use tracing::trace;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPath, EndPath, GdiFlush, GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkMode,
    SetTextColor, StrokePath, TextOutW, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, HDC, HFONT, HPEN,
    TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetWindowRect, UpdateLayeredWindow, HTTRANSPARENT, ULW_ALPHA, WM_NCHITTEST,
};

use crate::win::overlay::WindowState;
use crate::win::{theme, winapi};
use lol_lcu_core::app::viewmodel::{GameIcon, HudRowKind, HudStyle, LastMatchPanel, ScoreSection};

pub unsafe extern "system" fn hud_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: WndProc 由系统在创建窗口的线程调用，参数均为系统提供的有效值。
    unsafe {
        match msg {
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

pub unsafe fn paint_hud(hwnd: HWND, state: &mut WindowState) {
    // SAFETY: 调用方保证 hwnd 是本进程创建的 HUD 窗口；GDI 对象在使用期间有效并成对释放。
    unsafe {
        trace!("渲染 HUD1 (Path API 优化版)");
        let mut rect = RECT::default();
        let _ = GetWindowRect(hwnd, &mut rect);
        let window_width = rect.right - rect.left;
        let window_height = rect.bottom - rect.top;
        if window_width <= 0 || window_height <= 0 {
            return;
        }

        let WindowState {
            view_model,
            renderer,
            ..
        } = state;
        let screen_dc = GetDC(HWND::default());
        let font = renderer.font();
        let prophet_font = renderer.prophet_font();
        let outline_pen = renderer.outline_pen();
        let surface = renderer.hud_surface(screen_dc, window_width, window_height);
        let memory_dc = surface.memory_dc();
        ptr::write_bytes(
            surface.bits(),
            0,
            (window_width * window_height * 4) as usize,
        );

        SetBkMode(memory_dc, TRANSPARENT);

        let mut y = theme::HUD1_Y;
        let x = theme::HUD1_X;

        if view_model.hud1_visible {
            // 渲染标题
            if !view_model.hud1_title.is_empty() {
                let old_font = SelectObject(memory_dc, font);
                draw_optimized_stroked_text(
                    memory_dc,
                    &view_model.hud1_title,
                    x,
                    y,
                    theme::title(&view_model.hud_style),
                    outline_pen,
                );
                SelectObject(memory_dc, old_font);
                y += view_model.hud_style.title_height();
            }

            // 渲染列表内容
            let pixels = slice::from_raw_parts_mut(
                surface.bits_u32(),
                (window_width * window_height) as usize,
            );
            if let Some(panel) = &view_model.last_match_panel {
                paint_last_match(
                    memory_dc,
                    pixels,
                    window_width,
                    window_height,
                    x,
                    y,
                    panel,
                    &view_model.hud_style,
                    prophet_font,
                    outline_pen,
                );
            } else {
                const MEMBER_ICON_SIZE: i32 = 22;
                const MEMBER_ICON_GAP: i32 = 2;
                for row in &view_model.hud1_lines {
                    let color = theme::row_color(&row.kind, &view_model.hud_style);
                    let old_font = SelectObject(memory_dc, font);
                    draw_optimized_stroked_text(memory_dc, &row.text, x, y, color, outline_pen);
                    if !row.icons.is_empty() {
                        let text_width = measure_text(memory_dc, &row.text);
                        let mut icon_x = x + text_width + 8;
                        let icon_y = y + (view_model.hud_style.line_height - MEMBER_ICON_SIZE) / 2;
                        for icon in &row.icons {
                            blit_icon(
                                pixels,
                                window_width,
                                window_height,
                                icon_x,
                                icon_y,
                                MEMBER_ICON_SIZE,
                                icon,
                            );
                            icon_x += MEMBER_ICON_SIZE + MEMBER_ICON_GAP;
                        }
                    }
                    SelectObject(memory_dc, old_font);
                    y += view_model.hud_style.line_height;
                }
            }

            if !view_model.score_sections.is_empty() || view_model.score_notice.is_some() {
                y += view_model.hud_style.line_height / 2;
                if let Some(notice) = &view_model.score_notice {
                    let old_font = SelectObject(memory_dc, font);
                    draw_cell(
                        memory_dc,
                        notice,
                        x,
                        y,
                        (window_width - x - 20).max(120),
                        CellAlign::Left,
                        theme::color([255, 150, 90]),
                        outline_pen,
                    );
                    SelectObject(memory_dc, old_font);
                    y += view_model.hud_style.line_height;
                }
                if !view_model.score_sections.is_empty() {
                    paint_score_sections(
                        memory_dc,
                        pixels,
                        window_width,
                        window_height,
                        x,
                        y,
                        &view_model.score_sections,
                        &view_model.hud_style,
                        prophet_font,
                        outline_pen,
                    );
                }
            }
        }

        // 海克斯强化面板（右侧表格）
        if view_model.augment_panel_visible {
            const NAME_W: i32 = 240;
            const GRADE_X: i32 = 250;
            const GRADE_W: i32 = 70;
            const PERF_X: i32 = 330;
            const PERF_W: i32 = 100;
            const POP_X: i32 = 440;
            const POP_W: i32 = 100;
            const PANEL_WIDTH: i32 = POP_X + POP_W;

            let panel_x = (window_width - PANEL_WIDTH - 20).max(x);
            let mut panel_y = theme::HUD1_Y;
            if !view_model.augment_title.is_empty() {
                let old_font = SelectObject(memory_dc, font);
                draw_optimized_stroked_text(
                    memory_dc,
                    &view_model.augment_title,
                    panel_x,
                    panel_y,
                    theme::title(&view_model.hud_style),
                    outline_pen,
                );
                SelectObject(memory_dc, old_font);
                panel_y += view_model.hud_style.title_height();
            }

            if let Some(table) = &view_model.augment_table {
                let text_color = theme::row_color(&HudRowKind::Augment, &view_model.hud_style);
                let header_color = augment_rarity_color(&table.rarity);
                let old_font = SelectObject(memory_dc, font);
                for (column, width, label, align) in [
                    (0, NAME_W, "名称", CellAlign::Left),
                    (GRADE_X, GRADE_W, "评级", CellAlign::Left),
                    (PERF_X, PERF_W, "强度", CellAlign::Right),
                    (POP_X, POP_W, "受欢迎度", CellAlign::Right),
                ] {
                    draw_cell(
                        memory_dc,
                        label,
                        panel_x + column,
                        panel_y,
                        width,
                        align,
                        header_color,
                        outline_pen,
                    );
                }
                let mut row_y = panel_y + view_model.hud_style.line_height;
                for row in &table.rows {
                    draw_cell(
                        memory_dc,
                        &row.name,
                        panel_x,
                        row_y,
                        NAME_W,
                        CellAlign::Left,
                        text_color,
                        outline_pen,
                    );
                    let grade = if row.grade.is_empty() {
                        "-".to_owned()
                    } else {
                        row.grade.clone()
                    };
                    draw_cell(
                        memory_dc,
                        &grade,
                        panel_x + GRADE_X,
                        row_y,
                        GRADE_W,
                        CellAlign::Left,
                        text_color,
                        outline_pen,
                    );
                    let performance = row
                        .performance
                        .map_or_else(|| "-".to_owned(), |value| format!("{value:.2}"));
                    draw_cell(
                        memory_dc,
                        &performance,
                        panel_x + PERF_X,
                        row_y,
                        PERF_W,
                        CellAlign::Right,
                        text_color,
                        outline_pen,
                    );
                    let popular = row
                        .popular
                        .map_or_else(|| "-".to_owned(), |value| format!("{value:.2}"));
                    draw_cell(
                        memory_dc,
                        &popular,
                        panel_x + POP_X,
                        row_y,
                        POP_W,
                        CellAlign::Right,
                        text_color,
                        outline_pen,
                    );
                    row_y += view_model.hud_style.line_height;
                }
                SelectObject(memory_dc, old_font);
            } else {
                for row in &view_model.augment_lines {
                    let color = theme::row_color(&row.kind, &view_model.hud_style);
                    let old_font = SelectObject(memory_dc, font);
                    draw_optimized_stroked_text(
                        memory_dc,
                        &row.text,
                        panel_x,
                        panel_y,
                        color,
                        outline_pen,
                    );
                    SelectObject(memory_dc, old_font);
                    panel_y += view_model.hud_style.line_height;
                }
            }
        }

        // 后处理：将有像素的区域 Alpha 设为 255
        let _ = GdiFlush();
        let pixels =
            slice::from_raw_parts_mut(surface.bits(), (window_width * window_height * 4) as usize);
        let (pixels, _remainder) = pixels.as_chunks_mut::<4>();
        for pixel in pixels {
            if pixel[0] > 0 || pixel[1] > 0 || pixel[2] > 0 {
                pixel[3] = 255;
            }
        }

        let destination_point = POINT { x: 0, y: 0 };
        let source_point = POINT { x: 0, y: 0 };
        let destination_size = SIZE {
            cx: window_width,
            cy: window_height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 178,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            screen_dc,
            Some(&destination_point),
            Some(&destination_size),
            memory_dc,
            Some(&source_point),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );

        ReleaseDC(HWND::default(), screen_dc);
    }
}

/// 使用 GDI Path API 优化的高性能描边渲染。
unsafe fn draw_optimized_stroked_text(
    hdc: HDC,
    text: &str,
    x: i32,
    y: i32,
    color: COLORREF,
    pen: HPEN,
) {
    // SAFETY: hdc 是调用方创建并保持有效的设备上下文，GDI 对象在函数返回前释放。
    unsafe {
        let wide_text = winapi::to_wide(text);
        let text_slice = &wide_text[..wide_text.len() - 1];

        // 1. 绘制描边
        let old_pen = SelectObject(hdc, pen);

        let _ = BeginPath(hdc);
        let _ = TextOutW(hdc, x, y, text_slice);
        let _ = EndPath(hdc);

        // 将路径转化为描边轮廓并填充
        let _ = StrokePath(hdc);

        // 2. 绘制主体文字
        SetTextColor(hdc, color);
        let _ = TextOutW(hdc, x, y, text_slice);

        SelectObject(hdc, old_pen);
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "评分表绘制需要设备、像素表面、尺寸、原点与样式"
)]
fn paint_score_sections(
    hdc: HDC,
    pixels: &mut [u32],
    window_width: i32,
    window_height: i32,
    x: i32,
    mut y: i32,
    sections: &[ScoreSection],
    style: &HudStyle,
    font: HFONT,
    pen: HPEN,
) {
    const ICON_SIZE: i32 = 24;
    const ICON_GAP: i32 = 4;
    const NAME_TEXT_W: i32 = 220 - ICON_SIZE - ICON_GAP;
    const SCORE_W: i32 = 60;
    const KDA_W: i32 = 60;
    const WIN_W: i32 = 70;
    const DG_W: i32 = 70;
    const CHAMPION_W: i32 = 100;
    const TIER_W: i32 = 45;

    // 游戏内通常拿不到玩家名，只有头像；此时收窄姓名列，避免大片留白。
    let has_names = sections
        .iter()
        .flat_map(|section| &section.rows)
        .any(|row| !row.name.is_empty() && row.name != row.champion_name);
    let name_text_x = ICON_SIZE + ICON_GAP;
    let (score_x, kda_x, win_x, dg_x, champion_x, tier_x) = if has_names {
        (220, 280, 340, 410, 480, 580)
    } else {
        (44, 104, 164, 234, 304, 404)
    };

    let row_height = style.line_height;
    let text_color = theme::row_color(&HudRowKind::LastMatch, style);
    let my_team_color = theme::row_color(&HudRowKind::MyTeamHeader, style);
    let enemy_team_color = theme::row_color(&HudRowKind::EnemyTeamHeader, style);

    // SAFETY: hdc 由调用方持有；字体与画笔在调用期间有效。
    unsafe {
        let old_font = SelectObject(hdc, font);

        if has_names {
            draw_cell(
                hdc,
                "玩家",
                x + name_text_x,
                y,
                NAME_TEXT_W,
                CellAlign::Left,
                text_color,
                pen,
            );
        }
        for (column, width, label, align) in [
            (score_x, SCORE_W, "评分", CellAlign::Right),
            (kda_x, KDA_W, "KDA", CellAlign::Right),
            (win_x, WIN_W, "胜率", CellAlign::Right),
            (dg_x, DG_W, "伤转", CellAlign::Right),
            (champion_x, CHAMPION_W, "英雄", CellAlign::Right),
            (tier_x, TIER_W, "T", CellAlign::Left),
        ] {
            draw_cell(hdc, label, x + column, y, width, align, text_color, pen);
        }
        y += row_height;

        for section in sections {
            let color = if section.enemy {
                enemy_team_color
            } else {
                my_team_color
            };
            draw_optimized_stroked_text(
                hdc,
                if section.enemy {
                    "[敌方评分]"
                } else {
                    "[我方评分]"
                },
                x,
                y,
                color,
                pen,
            );
            y += row_height;

            for row in &section.rows {
                if let Some(icon) = &row.champion_icon {
                    blit_icon(
                        pixels,
                        window_width,
                        window_height,
                        x,
                        y + (row_height - ICON_SIZE) / 2,
                        ICON_SIZE,
                        icon,
                    );
                }
                if row.failed {
                    draw_cell(
                        hdc,
                        "加载失败",
                        x + name_text_x,
                        y,
                        (tier_x + TIER_W - name_text_x).max(120),
                        CellAlign::Left,
                        theme::color([255, 120, 96]),
                        pen,
                    );
                    y += row_height;
                    continue;
                }
                if has_names {
                    let name = if row.name == row.champion_name {
                        ""
                    } else {
                        row.name.as_str()
                    };
                    draw_cell(
                        hdc,
                        name,
                        x + name_text_x,
                        y,
                        NAME_TEXT_W,
                        CellAlign::Left,
                        text_color,
                        pen,
                    );
                }
                let score = row
                    .score
                    .map_or_else(|| "-".to_owned(), |value| format!("{value:.1}"));
                draw_cell(
                    hdc,
                    &score,
                    x + score_x,
                    y,
                    SCORE_W,
                    CellAlign::Right,
                    text_color,
                    pen,
                );
                let kda = row
                    .kda
                    .map_or_else(|| "-".to_owned(), |value| format!("{value:.1}"));
                draw_cell(
                    hdc,
                    &kda,
                    x + kda_x,
                    y,
                    KDA_W,
                    CellAlign::Right,
                    text_color,
                    pen,
                );
                let win_rate = row
                    .win_rate
                    .map_or_else(|| "-".to_owned(), |value| format!("{:.0}%", value * 100.0));
                draw_cell(
                    hdc,
                    &win_rate,
                    x + win_x,
                    y,
                    WIN_W,
                    CellAlign::Right,
                    text_color,
                    pen,
                );
                let damage_efficiency = row
                    .damage_gold_efficiency
                    .map_or_else(|| "-".to_owned(), |value| format!("{:.0}%", value * 100.0));
                draw_cell(
                    hdc,
                    &damage_efficiency,
                    x + dg_x,
                    y,
                    DG_W,
                    CellAlign::Right,
                    text_color,
                    pen,
                );
                let champion_win_rate = row
                    .champion_win_rate
                    .map_or_else(|| "-".to_owned(), |rate| format!("{:.0}%", rate * 100.0));
                draw_cell(
                    hdc,
                    &champion_win_rate,
                    x + champion_x,
                    y,
                    CHAMPION_W,
                    CellAlign::Right,
                    text_color,
                    pen,
                );
                let tier = row
                    .champion_tier
                    .map_or_else(String::new, |tier| format!("T{tier}"));
                draw_cell(
                    hdc,
                    &tier,
                    x + tier_x,
                    y,
                    TIER_W,
                    CellAlign::Left,
                    text_color,
                    pen,
                );
                y += row_height;
            }
        }

        SelectObject(hdc, old_font);
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "绘制表格需要同时传递设备、像素表面、尺寸、原点与样式"
)]
unsafe fn paint_last_match(
    hdc: HDC,
    pixels: &mut [u32],
    window_width: i32,
    window_height: i32,
    x: i32,
    mut y: i32,
    panel: &LastMatchPanel,
    style: &HudStyle,
    font: HFONT,
    pen: HPEN,
) {
    const ID_X: i32 = 0;
    const CHAMPION_X: i32 = 140;
    const KDA_X: i32 = 220;
    const SCORE_X: i32 = 290;
    const DAMAGE_X: i32 = 360;
    const DAMAGE_W: i32 = 120;
    const TAKEN_X: i32 = 490;
    const TAKEN_W: i32 = 120;
    const ITEMS_X: i32 = 620;
    const DAMAGE_BAR_W: i32 = 96;
    const DAMAGE_BAR_H: i32 = 6;
    const DAMAGE_BAR_TOP: i32 = 23;
    const ICON_SIZE: i32 = 22;
    const CHAMPION_ICON_SIZE: i32 = 26;
    const ICON_GAP: i32 = 2;
    const PHYSICAL_COLOR: [u8; 3] = [216, 120, 72];
    const MAGIC_COLOR: [u8; 3] = [72, 144, 192];
    const TRUE_COLOR: [u8; 3] = [190, 190, 190];

    let row_height = style.line_height.max(34) + 2;
    let text_color = theme::row_color(&HudRowKind::LastMatch, style);
    let my_team_color = theme::row_color(&HudRowKind::MyTeamHeader, style);
    let enemy_team_color = theme::row_color(&HudRowKind::EnemyTeamHeader, style);

    // SAFETY: hdc 与像素切片来自调用方的有效表面；文字绘制与像素填充互不越界。
    unsafe {
        let old_font = SelectObject(hdc, font);

        for (column, width, label, align) in [
            (ID_X, 140, "ID", CellAlign::Left),
            (CHAMPION_X, 80, "英雄", CellAlign::Left),
            (KDA_X, 70, "KDA", CellAlign::Right),
            (SCORE_X, 60, "评分", CellAlign::Right),
            (DAMAGE_X, DAMAGE_W, "伤害", CellAlign::Left),
            (TAKEN_X, TAKEN_W, "承伤", CellAlign::Left),
            (ITEMS_X, 150, "装备", CellAlign::Left),
        ] {
            draw_cell(hdc, label, x + column, y + 2, width, align, text_color, pen);
        }
        y += row_height;

        for team in &panel.teams {
            let team_color = if team.is_my_team {
                my_team_color
            } else {
                enemy_team_color
            };
            draw_optimized_stroked_text(hdc, &team.name, x + ID_X, y + 2, team_color, pen);
            y += row_height;

            let team_total_damage: f64 = team
                .rows
                .iter()
                .map(|row| row.damage_physical + row.damage_magic + row.damage_true)
                .sum();
            let team_total_taken: f64 = team.rows.iter().map(|row| row.damage_taken).sum();

            for row in &team.rows {
                if y + row_height > window_height {
                    break;
                }
                draw_cell(
                    hdc,
                    &row.player,
                    x + ID_X,
                    y + 2,
                    140,
                    CellAlign::Left,
                    text_color,
                    pen,
                );
                if let Some(icon) = &row.champion_icon {
                    blit_icon(
                        pixels,
                        window_width,
                        window_height,
                        x + CHAMPION_X + (80 - CHAMPION_ICON_SIZE) / 2,
                        y + (row_height - CHAMPION_ICON_SIZE) / 2,
                        CHAMPION_ICON_SIZE,
                        icon,
                    );
                } else {
                    draw_cell(
                        hdc,
                        &row.champion,
                        x + CHAMPION_X,
                        y + 2,
                        80,
                        CellAlign::Left,
                        text_color,
                        pen,
                    );
                }
                let kda = format!("{:.0}/{:.0}/{:.0}", row.kills, row.deaths, row.assists);
                draw_cell(
                    hdc,
                    &kda,
                    x + KDA_X,
                    y + 2,
                    70,
                    CellAlign::Right,
                    text_color,
                    pen,
                );
                draw_cell(
                    hdc,
                    &format!("{:.1}", row.akari_score),
                    x + SCORE_X,
                    y + 2,
                    60,
                    CellAlign::Right,
                    theme::color(style.palette.accent),
                    pen,
                );

                let total_damage = row.damage_physical + row.damage_magic + row.damage_true;
                let damage_share = if team_total_damage > 0.0 {
                    total_damage / team_total_damage
                } else {
                    0.0
                };
                draw_cell(
                    hdc,
                    &format!(
                        "{} {:.0}%",
                        format_thousands(total_damage),
                        damage_share * 100.0
                    ),
                    x + DAMAGE_X,
                    y + 2,
                    DAMAGE_W,
                    CellAlign::Left,
                    text_color,
                    pen,
                );
                paint_damage_bar(
                    pixels,
                    window_width,
                    window_height,
                    x + DAMAGE_X,
                    y + DAMAGE_BAR_TOP,
                    DAMAGE_BAR_W,
                    DAMAGE_BAR_H,
                    damage_share,
                    [row.damage_physical, row.damage_magic, row.damage_true],
                    [PHYSICAL_COLOR, MAGIC_COLOR, TRUE_COLOR],
                );

                let taken_share = if team_total_taken > 0.0 {
                    row.damage_taken / team_total_taken
                } else {
                    0.0
                };
                draw_cell(
                    hdc,
                    &format!(
                        "{} {:.0}%",
                        format_thousands(row.damage_taken),
                        taken_share * 100.0
                    ),
                    x + TAKEN_X,
                    y + 2,
                    TAKEN_W,
                    CellAlign::Left,
                    text_color,
                    pen,
                );
                paint_damage_bar(
                    pixels,
                    window_width,
                    window_height,
                    x + TAKEN_X,
                    y + DAMAGE_BAR_TOP,
                    DAMAGE_BAR_W,
                    DAMAGE_BAR_H,
                    taken_share,
                    [
                        row.damage_taken_physical,
                        row.damage_taken_magic,
                        row.damage_taken_true,
                    ],
                    [PHYSICAL_COLOR, MAGIC_COLOR, TRUE_COLOR],
                );

                let mut icon_x = x + ITEMS_X;
                for icon in &row.items {
                    blit_icon(
                        pixels,
                        window_width,
                        window_height,
                        icon_x,
                        y + (row_height - ICON_SIZE) / 2,
                        ICON_SIZE,
                        icon,
                    );
                    icon_x += ICON_SIZE + ICON_GAP;
                }

                y += row_height;
            }
        }

        SelectObject(hdc, old_font);
    }
}

fn format_thousands(value: f64) -> String {
    let digits = format!("{:.0}", value.max(0.0));
    let mut reversed = String::new();
    for (index, digit) in digits.chars().rev().enumerate() {
        if index > 0 && index % 3 == 0 {
            reversed.push(',');
        }
        reversed.push(digit);
    }
    reversed.chars().rev().collect()
}

#[expect(
    clippy::too_many_arguments,
    reason = "伤害条需要像素表面、尺寸、坐标、比例与配色"
)]
fn paint_damage_bar(
    pixels: &mut [u32],
    window_width: i32,
    window_height: i32,
    x: i32,
    y: i32,
    bar_width: i32,
    bar_height: i32,
    share: f64,
    damage: [f64; 3],
    colors: [[u8; 3]; 3],
) {
    fill_rect(
        pixels,
        window_width,
        window_height,
        x,
        y,
        bar_width,
        bar_height,
        [45, 45, 45],
    );
    let total: f64 = damage.iter().sum();
    if total <= 0.0 {
        return;
    }
    let overall = (f64::from(bar_width) * share.clamp(0.0, 1.0)).round() as i32;
    if overall <= 0 {
        return;
    }

    let mut offset = 0;
    for index in 0..2 {
        let width = (f64::from(overall) * (damage[index] / total)).round() as i32;
        let width = width.clamp(0, overall - offset);
        if width > 0 {
            fill_rect(
                pixels,
                window_width,
                window_height,
                x + offset,
                y,
                width,
                bar_height,
                colors[index],
            );
        }
        offset += width;
    }
    if offset < overall {
        fill_rect(
            pixels,
            window_width,
            window_height,
            x + offset,
            y,
            overall - offset,
            bar_height,
            colors[2],
        );
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "像素矩形填充需要表面、尺寸、坐标与颜色"
)]
fn fill_rect(
    pixels: &mut [u32],
    window_width: i32,
    window_height: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    color: [u8; 3],
) {
    let packed = 0xff00_0000
        | (u32::from(color[0]) << 16)
        | (u32::from(color[1]) << 8)
        | u32::from(color[2]);
    for py in y.max(0)..(y + height).min(window_height) {
        for px in x.max(0)..(x + width).min(window_width) {
            let index = (py * window_width + px) as usize;
            if let Some(pixel) = pixels.get_mut(index) {
                *pixel = packed;
            }
        }
    }
}

fn blit_icon(
    pixels: &mut [u32],
    window_width: i32,
    window_height: i32,
    x: i32,
    y: i32,
    size: i32,
    icon: &GameIcon,
) {
    if size <= 0 || icon.width == 0 || icon.height == 0 {
        return;
    }
    for py in 0..size {
        let source_y = (py as u32 * icon.height / size as u32).min(icon.height - 1);
        for px in 0..size {
            let source_x = (px as u32 * icon.width / size as u32).min(icon.width - 1);
            let source_index = ((source_y * icon.width + source_x) * 4) as usize;
            let alpha = icon.rgba.get(source_index + 3).copied().unwrap_or(0);
            if alpha == 0 {
                continue;
            }
            let red = u32::from(icon.rgba.get(source_index).copied().unwrap_or(0));
            let green = u32::from(icon.rgba.get(source_index + 1).copied().unwrap_or(0));
            let blue = u32::from(icon.rgba.get(source_index + 2).copied().unwrap_or(0));
            let alpha = u32::from(alpha);

            let dest_x = x + px;
            let dest_y = y + py;
            if dest_x < 0 || dest_y < 0 || dest_x >= window_width || dest_y >= window_height {
                continue;
            }
            let dest_index = (dest_y * window_width + dest_x) as usize;
            let Some(dest) = pixels.get(dest_index).copied() else {
                continue;
            };
            let inverse = 255 - alpha;
            let dest_red = (dest >> 16) & 0xff;
            let dest_green = (dest >> 8) & 0xff;
            let dest_blue = dest & 0xff;
            let red = (red * alpha + dest_red * inverse) / 255;
            let green = (green * alpha + dest_green * inverse) / 255;
            let blue = (blue * alpha + dest_blue * inverse) / 255;
            if let Some(pixel) = pixels.get_mut(dest_index) {
                *pixel = 0xff00_0000 | (red << 16) | (green << 8) | blue;
            }
        }
    }
}

#[derive(Clone, Copy)]
enum CellAlign {
    Left,
    Right,
}

fn measure_text(hdc: HDC, text: &str) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let wide = winapi::to_wide(text);
    let slice = &wide[..wide.len() - 1];
    let mut size = SIZE::default();
    // SAFETY: hdc 由调用方持有，字体已选入；文本切片在调用期间有效。
    let ok = unsafe { GetTextExtentPoint32W(hdc, slice, &mut size) };
    if ok.as_bool() {
        size.cx
    } else {
        0
    }
}

fn fit_text(hdc: HDC, text: &str, max_width: i32) -> String {
    if max_width <= 0 {
        return String::new();
    }
    if measure_text(hdc, text) <= max_width {
        return text.to_owned();
    }

    let chars: Vec<char> = text.chars().collect();
    for len in (0..chars.len()).rev() {
        let mut candidate: String = chars[..len].iter().collect();
        candidate.push('…');
        if measure_text(hdc, &candidate) <= max_width {
            return candidate;
        }
    }
    String::new()
}

fn augment_rarity_color(rarity: &str) -> COLORREF {
    match rarity {
        "彩" => theme::color([200, 150, 255]),
        "金" => theme::color([255, 205, 80]),
        "银" => theme::color([190, 205, 220]),
        _ => theme::color([200, 200, 200]),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "单元格绘制需要设备、文本、坐标、列宽、对齐与样式"
)]
fn draw_cell(
    hdc: HDC,
    text: &str,
    x: i32,
    y: i32,
    width: i32,
    align: CellAlign,
    color: COLORREF,
    pen: HPEN,
) {
    let fitted = fit_text(hdc, text, width);
    let used = measure_text(hdc, &fitted);
    let draw_x = match align {
        CellAlign::Left => x,
        CellAlign::Right => x + width - used,
    };
    // SAFETY: hdc 与画笔由调用方持有，字体已选入。
    unsafe {
        draw_optimized_stroked_text(hdc, &fitted, draw_x, y, color, pen);
    }
}
