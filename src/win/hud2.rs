//! HUD2: 大乱斗板凳席交互层。

use std::{ptr, slice};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetStockObject, ReleaseDC, RoundRect, SelectObject, SetBkMode, SetTextAlign,
    SetTextColor, TextOutW, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, NULL_BRUSH, TA_CENTER,
    TA_LEFT, TA_TOP, TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetWindowLongPtrW, GetWindowRect, UpdateLayeredWindow, GWLP_USERDATA, HTCLIENT,
    HTTRANSPARENT, ULW_ALPHA, WM_LBUTTONDOWN, WM_NCHITTEST,
};

use crate::win::overlay::WindowState;
use crate::win::{events, theme, winapi};
use lol_lcu_core::app::event::AppEvent;

// 布局常量 (1920x1080 模板)
const TEMPLATE_W: f64 = 1920.0;
const TEMPLATE_H: f64 = 1080.0;

const SLOT_START_X: f64 = 528.0;
const SLOT_START_Y: f64 = 16.0;
const SLOT_SIZE: f64 = 74.0;
const SLOT_GAP: f64 = 14.2;
const SLOTS_PADDING_H: f64 = 3.0;
const SLOTS_PADDING_V: f64 = 3.0;
const BENCH_LABEL_H: f64 = 18.0;
const BENCH_SLOT_COUNT: usize = 10;
const BENCH_L: f64 = SLOT_START_X - SLOTS_PADDING_H;
const BENCH_T: f64 = SLOT_START_Y - SLOTS_PADDING_V;
const BENCH_W: f64 = SLOT_SIZE * BENCH_SLOT_COUNT as f64
    + SLOT_GAP * (BENCH_SLOT_COUNT as f64 - 1.0)
    + SLOTS_PADDING_H * 2.0;
const BENCH_H: f64 = SLOT_SIZE + SLOTS_PADDING_V * 2.0 + BENCH_LABEL_H;
const BENCH_R: f64 = BENCH_L + BENCH_W;
const BENCH_B: f64 = BENCH_T + BENCH_H;

#[derive(Clone, Copy, Debug, Default)]
pub struct FloatRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl FloatRect {
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.width && py >= self.y && py < self.y + self.height
    }

    pub fn right(&self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.height
    }
}

/// 预乘 alpha 的填充色。
#[derive(Clone, Copy, Debug)]
struct Rgba {
    red: u8,
    green: u8,
    blue: u8,
    alpha: u8,
}

pub unsafe extern "system" fn bench_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: WndProc 由系统在创建窗口的线程调用；USERDATA 指向本线程创建并存活到进程结束的状态。
    unsafe {
        match msg {
            WM_NCHITTEST => {
                let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowState;
                if !state_ptr.is_null() {
                    let state = &*state_ptr;
                    let screen_x = (lparam.0 & 0xffff) as i16 as i32;
                    let screen_y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
                    let mut window_rect = RECT::default();
                    if GetWindowRect(hwnd, &mut window_rect).is_ok() {
                        let local_x = (screen_x - window_rect.left) as f64;
                        let local_y = (screen_y - window_rect.top) as f64;
                        if hit_slot(local_x, local_y, state).is_some() {
                            return LRESULT(HTCLIENT as isize);
                        }
                    }
                }
                LRESULT(HTTRANSPARENT as isize)
            }
            WM_LBUTTONDOWN => {
                let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowState;
                if !state_ptr.is_null() {
                    let state = &*state_ptr;
                    let client_x = (lparam.0 & 0xffff) as i16 as i32;
                    let client_y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
                    if let Some(index) = hit_slot(client_x as f64, client_y as f64, state) {
                        let champion_id = state.view_model.bench_champion_ids.get(index).copied();
                        if let Some(champion_id) = champion_id {
                            events::try_send(
                                &state.event_tx,
                                AppEvent::BenchClick {
                                    slot: index,
                                    champion_id,
                                },
                            );
                        }
                    }
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

pub fn get_bench_container_rect(window_width: i32, window_height: i32) -> FloatRect {
    let scale_x = window_width as f64 / TEMPLATE_W;
    let scale_y = window_height as f64 / TEMPLATE_H;
    FloatRect {
        x: BENCH_L * scale_x,
        y: BENCH_T * scale_y,
        width: (BENCH_R - BENCH_L) * scale_x,
        height: (BENCH_B - BENCH_T) * scale_y,
    }
}

pub fn get_slot_rect(
    index: usize,
    container: FloatRect,
    window_width: i32,
    window_height: i32,
) -> FloatRect {
    let scale_x = window_width as f64 / TEMPLATE_W;
    let scale_y = window_height as f64 / TEMPLATE_H;
    let slot_width = SLOT_SIZE * scale_x;
    let slot_height = SLOT_SIZE * scale_y;

    FloatRect {
        x: container.x
            + SLOTS_PADDING_H * scale_x
            + (index as f64 * (slot_width + SLOT_GAP * scale_x)),
        y: container.y + SLOTS_PADDING_V * scale_y,
        width: slot_width,
        height: slot_height,
    }
}

fn hit_slot(px: f64, py: f64, state: &WindowState) -> Option<usize> {
    if !state.view_model.hud2_visible {
        return None;
    }
    // 使用 LCU 实际尺寸计算参考容器
    let lcu_width = state.window_width;
    let lcu_height = state.window_height;
    if lcu_width <= 0 || lcu_height <= 0 {
        return None;
    }

    let full_container = get_bench_container_rect(lcu_width, lcu_height);
    // 局部坐标系中，容器起始于 (0,0)
    let local_container = FloatRect {
        x: 0.0,
        y: 0.0,
        width: full_container.width,
        height: full_container.height,
    };

    if !local_container.contains(px, py) {
        return None;
    }

    for index in 0..BENCH_SLOT_COUNT {
        let full_slot_rect = get_slot_rect(index, full_container, lcu_width, lcu_height);
        let slot_rect = FloatRect {
            x: full_slot_rect.x - full_container.x,
            y: full_slot_rect.y - full_container.y,
            width: full_slot_rect.width,
            height: full_slot_rect.height,
        };
        if slot_rect.contains(px, py) {
            return Some(index);
        }
    }
    None
}

pub unsafe fn paint_bench(hwnd: HWND, state: &mut WindowState) {
    // SAFETY: 调用方保证 hwnd 是本进程创建的板凳席窗口；GDI 对象在使用期间有效并成对释放。
    unsafe {
        let mut rect = RECT::default();
        let _ = GetWindowRect(hwnd, &mut rect);
        let hud_width = rect.right - rect.left;
        let hud_height = rect.bottom - rect.top;
        if hud_width <= 0 || hud_height <= 0 {
            return;
        }

        let WindowState {
            view_model,
            renderer,
            window_width,
            window_height,
            ..
        } = state;
        let lcu_width = *window_width;
        let lcu_height = *window_height;

        // 使用 LCU 实际尺寸计算缩放，而不是 HUD2 窗口自身尺寸
        if lcu_width <= 0 || lcu_height <= 0 {
            return;
        }

        let border_pen = renderer.bench_border_pen();
        let slot_pen = renderer.bench_slot_pen();
        let screen_dc = GetDC(HWND::default());
        let surface = renderer.bench_surface(screen_dc, hud_width, hud_height);
        let memory_dc = surface.memory_dc();

        // 初始化全透明
        ptr::write_bytes(surface.bits(), 0, (hud_width * hud_height * 4) as usize);
        let pixels =
            slice::from_raw_parts_mut(surface.bits_u32(), (hud_width * hud_height) as usize);

        if view_model.hud2_visible {
            // 在 HUD2 内部绘图时，容器相对于自身的坐标应为 (0,0)
            let full_container = get_bench_container_rect(lcu_width, lcu_height);
            let local_container = FloatRect {
                x: 0.0,
                y: 0.0,
                width: full_container.width,
                height: full_container.height,
            };
            let scale_y = lcu_height as f64 / TEMPLATE_H;

            // 填充容器背景 (Alpha=2)
            fill_rect_alpha(
                pixels,
                hud_width,
                hud_height,
                local_container,
                Rgba {
                    red: 0,
                    green: 0,
                    blue: 0,
                    alpha: 2,
                },
            );

            let old_pen = SelectObject(memory_dc, border_pen);
            let old_brush = SelectObject(memory_dc, GetStockObject(NULL_BRUSH));
            let _ = RoundRect(
                memory_dc,
                local_container.x as i32,
                local_container.y as i32,
                local_container.right() as i32,
                local_container.bottom() as i32,
                (10.0 * scale_y) as i32,
                (10.0 * scale_y) as i32,
            );

            SelectObject(memory_dc, slot_pen);
            for index in 0..BENCH_SLOT_COUNT {
                // 获取相对于 LCU 整体的槽位矩形，然后转换到局部坐标
                let full_slot_rect = get_slot_rect(index, full_container, lcu_width, lcu_height);
                let slot_rect = FloatRect {
                    x: full_slot_rect.x - full_container.x,
                    y: full_slot_rect.y - full_container.y,
                    width: full_slot_rect.width,
                    height: full_slot_rect.height,
                };

                if view_model.hud2_selected_slot == Some(index) {
                    fill_rect_alpha(
                        pixels,
                        hud_width,
                        hud_height,
                        slot_rect,
                        Rgba {
                            red: 130,
                            green: 255,
                            blue: 130,
                            alpha: 65,
                        },
                    );
                } else {
                    fill_rect_alpha(
                        pixels,
                        hud_width,
                        hud_height,
                        slot_rect,
                        Rgba {
                            red: 0,
                            green: 0,
                            blue: 0,
                            alpha: 2,
                        },
                    );
                }
                let _ = RoundRect(
                    memory_dc,
                    slot_rect.x as i32,
                    slot_rect.y as i32,
                    slot_rect.right() as i32,
                    slot_rect.bottom() as i32,
                    (8.0 * scale_y) as i32,
                    (8.0 * scale_y) as i32,
                );
            }

            SelectObject(memory_dc, old_pen);
            SelectObject(memory_dc, old_brush);

            SetBkMode(memory_dc, TRANSPARENT);
            SetTextColor(memory_dc, theme::bench_label(&view_model.hud_style));
            let old_font = SelectObject(memory_dc, renderer.bench_font());
            SetTextAlign(memory_dc, TA_CENTER | TA_TOP);
            for (index, label) in view_model
                .bench_labels
                .iter()
                .enumerate()
                .take(BENCH_SLOT_COUNT)
            {
                if label.is_empty() {
                    continue;
                }
                let full_slot_rect = get_slot_rect(index, full_container, lcu_width, lcu_height);
                let slot_rect = FloatRect {
                    x: full_slot_rect.x - full_container.x,
                    y: full_slot_rect.y - full_container.y,
                    width: full_slot_rect.width,
                    height: full_slot_rect.height,
                };
                let wide = winapi::to_wide(label);
                let text = &wide[..wide.len() - 1];
                let center_x = (slot_rect.x + slot_rect.width / 2.0) as i32;
                let label_y = (slot_rect.bottom() + 1.0) as i32;
                SetTextColor(memory_dc, theme::outline(&view_model.hud_style));
                let _ = TextOutW(memory_dc, center_x + 1, label_y + 1, text);
                SetTextColor(memory_dc, theme::bench_label(&view_model.hud_style));
                let _ = TextOutW(memory_dc, center_x, label_y, text);
            }
            SetTextAlign(memory_dc, TA_LEFT | TA_TOP);
            SelectObject(memory_dc, old_font);
        }

        let destination_point = POINT {
            x: rect.left,
            y: rect.top,
        };
        let source_point = POINT { x: 0, y: 0 };
        let destination_size = SIZE {
            cx: hud_width,
            cy: hud_height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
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

fn fill_rect_alpha(
    pixels: &mut [u32],
    window_width: i32,
    window_height: i32,
    rect: FloatRect,
    color: Rgba,
) {
    let x0 = rect.x.round() as i32;
    let y0 = rect.y.round() as i32;
    let x1 = (rect.x + rect.width).round() as i32;
    let y1 = (rect.y + rect.height).round() as i32;

    let alpha_factor = f32::from(color.alpha) / 255.0;
    let red = (f32::from(color.red) * alpha_factor) as u32;
    let green = (f32::from(color.green) * alpha_factor) as u32;
    let blue = (f32::from(color.blue) * alpha_factor) as u32;
    let packed = (u32::from(color.alpha) << 24) | (red << 16) | (green << 8) | blue;

    for y in y0.max(0)..y1.min(window_height) {
        for x in x0.max(0)..x1.min(window_width) {
            pixels[(y * window_width + x) as usize] = packed;
        }
    }
}
