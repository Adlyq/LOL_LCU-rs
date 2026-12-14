//! HUD 渲染资源：字体与 DIB 表面在 UI 线程内复用，避免每次重绘都分配 GDI 对象。

use std::ffi::c_void;
use std::{mem, ptr};

use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, DeleteDC, DeleteObject,
    SelectObject, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DIB_RGB_COLORS, FF_DONTCARE, FW_BOLD, HBITMAP, HDC, HFONT, HGDIOBJ, HPEN,
    OUT_DEFAULT_PRECIS, PS_SOLID, VARIABLE_PITCH,
};

use crate::win::{theme, winapi};

/// 可复用的 DIB 表面。
pub struct Surface {
    width: i32,
    height: i32,
    memory_dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    bits: *mut c_void,
}

impl Default for Surface {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            memory_dc: HDC(ptr::null_mut()),
            bitmap: HBITMAP(ptr::null_mut()),
            old_bitmap: HGDIOBJ(ptr::null_mut()),
            bits: ptr::null_mut(),
        }
    }
}

impl Surface {
    /// 确保表面尺寸匹配；尺寸变化时重新分配。
    pub fn ensure(&mut self, screen_dc: HDC, width: i32, height: i32) {
        if width == self.width && height == self.height && !self.memory_dc.is_invalid() {
            return;
        }
        self.release();
        if width <= 0 || height <= 0 {
            return;
        }

        // SAFETY: 使用屏幕 DC 创建兼容 DC 与 DIB；句柄在 `release`/`Drop` 中释放。
        unsafe {
            let memory_dc = CreateCompatibleDC(screen_dc);
            let bitmap_info = BITMAPINFOHEADER {
                biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let mut bits = ptr::null_mut();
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
            self.width = width;
            self.height = height;
            self.memory_dc = memory_dc;
            self.bitmap = bitmap;
            self.old_bitmap = old_bitmap;
            self.bits = bits;
        }
    }

    pub fn memory_dc(&self) -> HDC {
        self.memory_dc
    }

    pub fn bits(&self) -> *mut u8 {
        self.bits as *mut u8
    }

    pub fn bits_u32(&self) -> *mut u32 {
        self.bits as *mut u32
    }

    fn release(&mut self) {
        if self.memory_dc.is_invalid() {
            return;
        }
        // SAFETY: 恢复旧位图并释放本表面持有的 GDI 对象；只执行一次。
        unsafe {
            SelectObject(self.memory_dc, self.old_bitmap);
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap);
            }
            let _ = DeleteDC(self.memory_dc);
        }
        self.width = 0;
        self.height = 0;
        self.memory_dc = HDC(ptr::null_mut());
        self.bitmap = HBITMAP(ptr::null_mut());
        self.old_bitmap = HGDIOBJ(ptr::null_mut());
        self.bits = ptr::null_mut();
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.release();
    }
}

/// HUD 的字体与两个窗口表面。
pub struct HudRenderer {
    font: HFONT,
    prophet_font: HFONT,
    bench_font: HFONT,
    outline_pen: HPEN,
    bench_border_pen: HPEN,
    bench_slot_pen: HPEN,
    hud_surface: Surface,
    bench_surface: Surface,
}

impl HudRenderer {
    /// 创建 HUD 字体；必须在 UI 线程调用。
    pub fn new() -> Self {
        let face_name = winapi::to_wide("Microsoft YaHei");
        // SAFETY: 字体句柄在 UI 线程创建并持有到 `Drop`；字体名缓冲区在调用期间有效。
        unsafe {
            let font = CreateFontW(
                theme::TITLE_FONT_SIZE,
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
                theme::SCORE_FONT_SIZE,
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
            let outline_pen = CreatePen(PS_SOLID, 3, theme::outline());
            let bench_font = CreateFontW(
                theme::BENCH_FONT_SIZE,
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
            let bench_border_pen = CreatePen(PS_SOLID, 1, theme::bench_border());
            let bench_slot_pen = CreatePen(PS_SOLID, 1, theme::bench_slot());
            Self {
                font,
                prophet_font,
                bench_font,
                outline_pen,
                bench_border_pen,
                bench_slot_pen,
                hud_surface: Surface::default(),
                bench_surface: Surface::default(),
            }
        }
    }

    pub fn font(&self) -> HFONT {
        self.font
    }

    pub fn prophet_font(&self) -> HFONT {
        self.prophet_font
    }

    pub fn bench_font(&self) -> HFONT {
        self.bench_font
    }

    pub fn outline_pen(&self) -> HPEN {
        self.outline_pen
    }

    pub fn bench_border_pen(&self) -> HPEN {
        self.bench_border_pen
    }

    pub fn bench_slot_pen(&self) -> HPEN {
        self.bench_slot_pen
    }

    pub fn hud_surface(&mut self, screen_dc: HDC, width: i32, height: i32) -> &mut Surface {
        self.hud_surface.ensure(screen_dc, width, height);
        &mut self.hud_surface
    }

    pub fn bench_surface(&mut self, screen_dc: HDC, width: i32, height: i32) -> &mut Surface {
        self.bench_surface.ensure(screen_dc, width, height);
        &mut self.bench_surface
    }
}

impl Drop for HudRenderer {
    fn drop(&mut self) {
        // SAFETY: 只删除本对象创建的字体；表面由各自的 Drop 释放。
        unsafe {
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font);
            }
            if !self.prophet_font.is_invalid() {
                let _ = DeleteObject(self.prophet_font);
            }
            if !self.bench_font.is_invalid() {
                let _ = DeleteObject(self.bench_font);
            }
            for pen in [self.outline_pen, self.bench_border_pen, self.bench_slot_pen] {
                if !pen.is_invalid() {
                    let _ = DeleteObject(pen);
                }
            }
        }
    }
}
