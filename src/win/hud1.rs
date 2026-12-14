//! HUD1: 左上角信息面板。

use std::{ptr, slice};

use tracing::trace;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPath, EndPath, GetDC, ReleaseDC, SelectObject, SetBkMode, SetTextColor, StrokePath,
    TextOutW, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, HDC, HPEN, TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetWindowRect, UpdateLayeredWindow, HTTRANSPARENT, ULW_ALPHA, WM_NCHITTEST,
};

use crate::win::overlay::WindowState;
use crate::win::{theme, winapi};
use lol_lcu_core::app::viewmodel::HudRowKind;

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
        for row in &view_model.hud1_lines {
            let color = theme::row_color(&row.kind, &view_model.hud_style);
            let font = if matches!(row.kind, HudRowKind::Score { .. }) {
                prophet_font
            } else {
                font
            };
            let old_font = SelectObject(memory_dc, font);
            draw_optimized_stroked_text(memory_dc, &row.text, x, y, color, outline_pen);
            SelectObject(memory_dc, old_font);
            y += view_model.hud_style.line_height;
        }

        // 海克斯强化面板（右侧）
        if view_model.augment_panel_visible {
            let panel_width = 360;
            let panel_x = (window_width - panel_width - 20).max(x);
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

        // 后处理：将有像素的区域 Alpha 设为 255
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
