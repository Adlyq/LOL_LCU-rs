//! HUD1: 左上角信息面板。

use std::ffi::c_void;
use std::{mem, ptr, slice};

use tracing::trace;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPath, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, DeleteDC,
    DeleteObject, EndPath, GetDC, ReleaseDC, SelectObject, SetBkMode, SetTextColor, StrokePath,
    TextOutW, AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, FF_DONTCARE, FW_BOLD, HDC,
    OUT_DEFAULT_PRECIS, PS_SOLID, TRANSPARENT, VARIABLE_PITCH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetWindowRect, UpdateLayeredWindow, HTTRANSPARENT, ULW_ALPHA, WM_NCHITTEST,
};

use crate::win::overlay::WindowState;
use crate::win::{base, winapi};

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

pub unsafe fn paint_hud(hwnd: HWND, state: &WindowState) {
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

        let screen_dc = GetDC(HWND::default());
        let memory_dc = CreateCompatibleDC(screen_dc);

        let bitmap_info = BITMAPINFOHEADER {
            biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: window_width,
            biHeight: -window_height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut bits: *mut c_void = ptr::null_mut();
        let bitmap = CreateDIBSection(
            memory_dc,
            &BITMAPINFO {
                bmiHeader: bitmap_info,
                ..Default::default()
            },
            DIB_RGB_COLORS,
            &mut bits,
            HANDLE::default(),
            0,
        )
        .expect("无法创建 DIBSection");
        let old_bitmap = SelectObject(memory_dc, bitmap);
        ptr::write_bytes(bits, 0, (window_width * window_height * 4) as usize);

        let face_name = winapi::to_wide("Microsoft YaHei");
        let font = CreateFontW(
            22,
            0,
            0,
            0,
            FW_BOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            ANTIALIASED_QUALITY.0 as u32,
            (VARIABLE_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face_name.as_ptr()),
        );
        let prophet_font = CreateFontW(
            20,
            0,
            0,
            0,
            FW_BOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            ANTIALIASED_QUALITY.0 as u32,
            (VARIABLE_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face_name.as_ptr()),
        );

        SetBkMode(memory_dc, TRANSPARENT);

        let mut y = 40;
        let x = 10;

        // 渲染标题
        if !state.view_model.hud1_title.is_empty() {
            let old_font = SelectObject(memory_dc, font);
            draw_optimized_stroked_text(
                memory_dc,
                &state.view_model.hud1_title,
                x,
                y,
                base::rgb(0, 255, 0),
            );
            SelectObject(memory_dc, old_font);
            y += 32;
        }

        // 渲染列表内容
        for line in &state.view_model.hud1_lines {
            let color = if line.contains("通天代") {
                base::rgb(255, 215, 0)
            } else if line.contains("小代") {
                base::rgb(255, 100, 255)
            } else if line.contains("上等马") {
                base::rgb(255, 80, 80)
            } else if line.contains("中等马") {
                base::rgb(100, 255, 100)
            } else if line.contains("获取失败") || line.contains("加载中") {
                base::rgb(120, 120, 120)
            } else if line.contains("[蓝方]") || line.contains("[我方评分]") {
                base::rgb(100, 149, 237)
            } else if line.contains("[红方]") || line.contains("[敌方评分]") {
                base::rgb(255, 69, 0)
            } else if line.starts_with('[') {
                base::rgb(0, 255, 255)
            } else {
                base::rgb(200, 200, 200)
            };

            let font = if line.contains("评分:") {
                prophet_font
            } else {
                font
            };
            let old_font = SelectObject(memory_dc, font);
            draw_optimized_stroked_text(memory_dc, line, x, y, color);
            SelectObject(memory_dc, old_font);
            y += 24;
        }

        // 后处理：将有像素的区域 Alpha 设为 255
        let pixels =
            slice::from_raw_parts_mut(bits as *mut u8, (window_width * window_height * 4) as usize);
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

        let _ = DeleteObject(font);
        let _ = DeleteObject(prophet_font);
        SelectObject(memory_dc, old_bitmap);
        let _ = DeleteObject(bitmap);
        let _ = DeleteDC(memory_dc);
        ReleaseDC(HWND::default(), screen_dc);
    }
}

/// 使用 GDI Path API 优化的高性能描边渲染。
unsafe fn draw_optimized_stroked_text(hdc: HDC, text: &str, x: i32, y: i32, color: COLORREF) {
    // SAFETY: hdc 是调用方创建并保持有效的设备上下文，GDI 对象在函数返回前释放。
    unsafe {
        let wide_text = winapi::to_wide(text);
        let text_slice = &wide_text[..wide_text.len() - 1];

        // 1. 绘制描边
        let pen = CreatePen(PS_SOLID, 3, base::rgb(10, 10, 10)); // 3像素宽的黑色描边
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
        let _ = DeleteObject(pen);
    }
}
