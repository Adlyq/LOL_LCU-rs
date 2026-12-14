//! 跨线程窗口句柄与颜色工具。

use windows::Win32::Foundation::{COLORREF, HWND};

#[derive(Clone, Copy, Debug)]
pub struct SendHwnd(pub HWND);

// SAFETY: HWND 是进程内的整数句柄；本类型只用于向 UI 线程投递消息，不携带 Rust 引用。
unsafe impl Send for SendHwnd {}
// SAFETY: 同上，跨线程共享句柄只用于 PostMessageW。
unsafe impl Sync for SendHwnd {}

pub fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
    COLORREF(red as u32 | ((green as u32) << 8) | ((blue as u32) << 16))
}
